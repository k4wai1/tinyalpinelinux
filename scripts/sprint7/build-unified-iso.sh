#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build-unified-iso.sh - build a medium-mode TinyAlpine ISO reproducibly.
#
# It can take a prebuilt guest root (--root-dir / --root) or assemble one from
# the Sprint 4 recipe, then squashes it and calls iso-builder/build-iso.sh
# --medium with the kernel, init, busybox and extensions (root + glibc +
# docker + opencode). Heavy userspace tools run inside an Alpine 3.22
# container so the small host only needs Docker.
#
# Usage:
#   build-unified-iso.sh \
#     (--kernel FILE | --kernel-tarball FILE) [--kernel-config FILE] \
#     --init FILE --busybox FILE \
#     (--core-dir DIR --desktop-dir DIR | --root-dir DIR | --root FILE) \
#     [--mango FILE] [--overlay DIR] [--modules-dir DIR] \
#     [--extension FILE]... [--extensions-dir DIR]... \
#     [--iso-name FILE] [--cmdline-extra ARGS] [--firmware-extra DIR] \
#     --out DIR [--scratch DIR] [--keep]
#
# Exit codes: 0 ok, 1 runtime error, 2 usage error.

set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"

KERNEL=""
KERNEL_TARBALL=""
KERNEL_CONFIG=""
INIT_BIN=""
BUSYBOX=""
CORE_DIR=""
DESKTOP_DIR=""
MANGO=""
OVERLAY=""
MODULES_DIR=""
ROOT=""
ROOT_DIR=""
OUT_DIR=""
SCRATCH=""
ISO_NAME=""
CMDLINE_EXTRA=""
FIRMWARE_EXTRA=""
KEEP=0
EXTS=()
MODULES=()

usage() {
    sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

die() { echo "build-unified-iso: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help) usage; exit 0 ;;
        -k|--kernel) [ $# -ge 2 ] || die "--kernel needs a value"; KERNEL="$2"; shift ;;
        --kernel-tarball) [ $# -ge 2 ] || die "--kernel-tarball needs a value"; KERNEL_TARBALL="$2"; shift ;;
        --kernel-config) [ $# -ge 2 ] || die "--kernel-config needs a value"; KERNEL_CONFIG="$2"; shift ;;
        -i|--init) [ $# -ge 2 ] || die "--init needs a value"; INIT_BIN="$2"; shift ;;
        -b|--busybox) [ $# -ge 2 ] || die "--busybox needs a value"; BUSYBOX="$2"; shift ;;
        --core-dir) [ $# -ge 2 ] || die "--core-dir needs a value"; CORE_DIR="$2"; shift ;;
        --desktop-dir) [ $# -ge 2 ] || die "--desktop-dir needs a value"; DESKTOP_DIR="$2"; shift ;;
        --mango) [ $# -ge 2 ] || die "--mango needs a value"; MANGO="$2"; shift ;;
        --overlay) [ $# -ge 2 ] || die "--overlay needs a value"; OVERLAY="$2"; shift ;;
        --modules-dir) [ $# -ge 2 ] || die "--modules-dir needs a value"; MODULES_DIR="$2"; shift ;;
        -r|--root) [ $# -ge 2 ] || die "--root needs a value"; ROOT="$2"; shift ;;
        --root-dir) [ $# -ge 2 ] || die "--root-dir needs a value"; ROOT_DIR="$2"; shift ;;
        -e|--extension) [ $# -ge 2 ] || die "--extension needs a value"; EXTS+=("$2"); shift ;;
        -m|--module) [ $# -ge 2 ] || die "--module needs a value"; MODULES+=("$2"); shift ;;
        --extensions-dir) [ $# -ge 2 ] || die "--extensions-dir needs a value"; EXTS+=("$2"/*.sqfs); shift ;;
        -o|--out) [ $# -ge 2 ] || die "--out needs a value"; OUT_DIR="$2"; shift ;;
        --iso-name) [ $# -ge 2 ] || die "--iso-name needs a value"; ISO_NAME="$2"; shift ;;
        --cmdline-extra) [ $# -ge 2 ] || die "--cmdline-extra needs a value"; CMDLINE_EXTRA="$2"; shift ;;
        --firmware-extra) [ $# -ge 2 ] || die "--firmware-extra needs a value"; FIRMWARE_EXTRA="$2"; shift ;;
        --scratch) [ $# -ge 2 ] || die "--scratch needs a value"; SCRATCH="$2"; shift ;;
        --keep) KEEP=1 ;;
        *) die "unknown argument: $1 (try --help)" ;;
    esac
    shift
done

[ -n "$OUT_DIR" ] || die "--out is required"
SCRATCH="${SCRATCH:-$OUT_DIR/scratch}"
mkdir -p "$OUT_DIR" "$SCRATCH"
FIRMWARE_EXTRA=${FIRMWARE_EXTRA%/}
if [ -n "$FIRMWARE_EXTRA" ]; then
    [ -d "$FIRMWARE_EXTRA" ] || die "--firmware-extra is not a directory: $FIRMWARE_EXTRA"
    FIRMWARE_EXTRA="$(cd "$FIRMWARE_EXTRA" && pwd -P)"
fi
OUT_DIR="$(cd "$OUT_DIR" && pwd -P)"
SCRATCH="$(cd "$SCRATCH" && pwd -P)"

if [ -n "$KERNEL_TARBALL" ]; then
    [ -f "$KERNEL_TARBALL" ] || die "kernel tarball not found: $KERNEL_TARBALL"
elif [ -n "$KERNEL" ]; then
    [ -f "$KERNEL" ] || die "kernel not found: $KERNEL"
else
    die "one of --kernel or --kernel-tarball is required"
fi

if [ -z "$ROOT" ]; then
    if [ -n "$ROOT_DIR" ]; then
        [ -d "$ROOT_DIR" ] || die "root dir not found: $ROOT_DIR"
    else
        [ -n "$CORE_DIR" ] || die "--core-dir is required when assembling a guest root"
        [ -n "$DESKTOP_DIR" ] || die "--desktop-dir is required when assembling a guest root"
    fi
fi

# Build the guest rootfs overlay from the repository unless one is supplied.
OVERLAY_STAGE="$SCRATCH/rootfs-overlay"
rm -rf "$OVERLAY_STAGE"
if [ -n "$OVERLAY" ]; then
    cp -a "$OVERLAY" "$OVERLAY_STAGE"
else
    mkdir -p "$OVERLAY_STAGE/etc/tinyalpine/applications" \
             "$OVERLAY_STAGE/etc/tinyalpine/mango" \
             "$OVERLAY_STAGE/usr/bin" "$OVERLAY_STAGE/usr/share/tinyalpine"
    cp "$REPO/scripts/sprint4-boot/rc.init" "$OVERLAY_STAGE/etc/tinyalpine/rc.init"
    cp "$REPO/desktop/session.sh" "$OVERLAY_STAGE/usr/bin/tinyalpine-session"
    cp "$REPO/desktop/ext-toggle.sh" "$OVERLAY_STAGE/usr/bin/ext-toggle.sh"
    cp "$REPO/desktop/mangowc/config.conf" "$OVERLAY_STAGE/etc/tinyalpine/mango/config.conf"
    cp "$REPO/desktop/tinyalpine-desktop.conf" "$OVERLAY_STAGE/etc/tinyalpine/desktop.conf"
    cp "$REPO/desktop/tinyalpine-launcher.conf" "$OVERLAY_STAGE/etc/tinyalpine/launcher.conf"
    cp "$REPO/desktop/extensions.conf" "$OVERLAY_STAGE/etc/tinyalpine/extensions.conf"
    # Module exclusion rules and the modprobe wrapper that honours them.
    mkdir -p "$OVERLAY_STAGE/etc/modprobe.d" "$OVERLAY_STAGE/sbin"
    cp "$REPO/iso-builder/rootfs-overlay/etc/modprobe.d/tinyalpine-blacklist.conf" \
        "$OVERLAY_STAGE/etc/modprobe.d/tinyalpine-blacklist.conf"
    cp "$REPO/iso-builder/rootfs-overlay/etc/tinyalpine/module-exclusions.conf" \
        "$OVERLAY_STAGE/etc/tinyalpine/module-exclusions.conf"
    cp "$REPO/iso-builder/rootfs-overlay/sbin/modprobe-ta" "$OVERLAY_STAGE/sbin/modprobe-ta"
    chmod 755 "$OVERLAY_STAGE/sbin/modprobe-ta"
    cp "$REPO"/desktop/applications/*.desktop "$OVERLAY_STAGE/etc/tinyalpine/applications/"
    printf 'tinyalpine\n' > "$OVERLAY_STAGE/etc/hostname"
    cat > "$OVERLAY_STAGE/etc/os-release" <<'EOF'
NAME="TinyAlpine"
ID=tinyalpine
VERSION_ID="0.1"
PRETTY_NAME="TinyAlpine 0.1 (musl)"
EOF
    chmod 755 "$OVERLAY_STAGE/usr/bin/tinyalpine-session" \
              "$OVERLAY_STAGE/usr/bin/ext-toggle.sh" \
              "$OVERLAY_STAGE/etc/tinyalpine/rc.init"
fi

# Sprint 7 runtime hooks are always staged so rc.init can source them.
mkdir -p "$OVERLAY_STAGE/usr/lib/tinyalpine"
cp "$REPO/scripts/sprint7/guest-hooks.sh" \
   "$OVERLAY_STAGE/usr/lib/tinyalpine/sprint7-hooks.sh"
chmod 755 "$OVERLAY_STAGE/usr/lib/tinyalpine/sprint7-hooks.sh"

INNER="$SCRATCH/inner-build.sh"
cat > "$INNER" <<'INNER_EOF'
set -euo pipefail
W="$1"
REPO="$2"
KERNEL="$3"; KERNEL_TARBALL="$4"; KERNEL_CONFIG="$5"
INIT_BIN="$6"; BUSYBOX="$7"
CORE_DIR="$8"; DESKTOP_DIR="$9"; MANGO="${10}"; OVERLAY_STAGE="${11}"
MODULES_DIR="${12}"; ROOT="${13}"; ROOT_DIR="${14}"; OUT_DIR="${15}"
KEEP="${16}"; ISO_NAME="${17}"; CMDLINE_EXTRA="${18}"; FIRMWARE_EXTRA="${19}"; EXTCOUNT="${20}"; shift 20
EXTS=(); MODULES=()
i=0
while [ "$i" -lt "$EXTCOUNT" ]; do EXTS+=("$1"); shift; i=$((i+1)); done
while [ "$#" -gt 0 ]; do MODULES+=("$1"); shift; done

APK_PKGS="bash squashfs-tools syslinux mtools dosfstools e2fsprogs xorriso grub grub-efi zstd cpio binutils file coreutils kmod"
if ! command -v mksquashfs >/dev/null 2>&1 || ! command -v xorriso >/dev/null 2>&1 || \
   ! command -v mkfs.vfat >/dev/null 2>&1 || ! command -v zstd >/dev/null 2>&1 || \
   ! command -v strings >/dev/null 2>&1; then
    apk add --no-cache $APK_PKGS >/dev/null
fi

# kernel_release KERNEL_CONFIG: the exact kernel version string from the
# config shipped with bzImage in the same CI artifact tarball
# ("# Linux/x86 6.18.67 Kernel Configuration" + CONFIG_LOCALVERSION).
kernel_release() {
    _cfg="$1"
    [ -f "$_cfg" ] || return 1
    _base=$(sed -n 's/^# Linux\/x86 \([0-9][^ ]*\) Kernel Configuration.*/\1/p' "$_cfg" | head -1)
    [ -n "$_base" ] || return 1
    _local=$(sed -n 's/^CONFIG_LOCALVERSION="\(.*\)"/\1/p' "$_cfg" | head -1)
    printf '%s%s\n' "$_base" "$_local"
}

# Fail fast when the kernel image and the module bundle disagree: a mismatch
# only shows up at boot as "Exec format error"/unknown symbols.
verify_kernel_modules() {
    _config="$1"; _modules_dir="$2"
    [ -n "$_modules_dir" ] && [ -d "$_modules_dir" ] || return 0
    _mod_ver=$(find "$_modules_dir" -mindepth 1 -maxdepth 1 -type d -print -quit | sed 's#.*/##')
    if [ -z "$_mod_ver" ]; then
        echo "verify-kernel-modules: module directory $_modules_dir has no version tree" >&2
        exit 1
    fi
    _kernel_ver=$(kernel_release "$_config") || {
        echo "verify-kernel-modules: cannot read the kernel release from $_config" >&2
        exit 1
    }
    if [ "$_kernel_ver" != "$_mod_ver" ]; then
        echo "verify-kernel-modules: bzImage is '$_kernel_ver' but /lib/modules has '$_mod_ver'" >&2
        exit 1
    fi
    _list="$W/verify-modules.list"
    find "$_modules_dir/$_mod_ver" -type f -name '*.ko*' -print | sort > "$_list"
    if [ ! -s "$_list" ]; then
        echo "verify-kernel-modules: no .ko modules under $_modules_dir/$_mod_ver" >&2
        exit 1
    fi
    _checked=0
    while IFS= read -r _sample; do
        [ -n "$_sample" ] || continue
        # Read the whole stream: an early-exit `grep -m1` closes the pipe and
        # under `pipefail` turns a successful match into SIGPIPE (exit 141).
        _vermagic=$( (zstd -dc "$_sample" 2>/dev/null || cat "$_sample") | \
            strings | awk '
                {
                    for (i = 1; i <= NF; i++) {
                        if (!seen && $i ~ /^vermagic=/) {
                            value = $i
                            seen = 1
                        }
                    }
                }
                END {
                    if (seen) {
                        sub(/^vermagic=/, "", value)
                        print value
                    }
                }')
        case "$_vermagic" in
            "$_mod_ver"*) ;;
            *) echo "verify-kernel-modules: vermagic '$_vermagic' does not match '$_mod_ver' ($_sample)" >&2
               rm -f "$_list"
               exit 1 ;;
        esac
        _checked=$((_checked + 1))
    done < "$_list"
    rm -f "$_list"
    echo "verify-kernel-modules: OK ($_mod_ver, $_checked modules checked)"
}

if [ -n "$KERNEL_TARBALL" ]; then
    mkdir -p "$W/kernel-extract"
    # The builder container ships BusyBox tar, which lacks --zstd; decompress
    # explicitly with the zstd package already in APK_PKGS.
    zstd -dc "$KERNEL_TARBALL" | tar -xf - -C "$W/kernel-extract"
    KERNEL="$(find "$W/kernel-extract" -type f -name bzImage -print -quit)"
    [ -n "$KERNEL" ] || { echo "no bzImage in $KERNEL_TARBALL" >&2; exit 1; }
    if [ -z "$KERNEL_CONFIG" ]; then
        KERNEL_CONFIG="$(find "$W/kernel-extract" -type f -name 'config-*' -print -quit || true)"
    fi
    if [ -z "$MODULES_DIR" ]; then
        MODULES_DIR="$W/kernel-extract/lib/modules"
    fi
fi
[ -n "$KERNEL_CONFIG" ] && [ -f "$KERNEL_CONFIG" ] || {
    echo "kernel config not found (medium mode needs ISO9660=y)" >&2; exit 1; }
[ -n "$KERNEL" ] && [ -f "$KERNEL" ] || { echo "bzImage not found" >&2; exit 1; }
[ -f "$INIT_BIN" ] && [ -f "$BUSYBOX" ] || { echo "init/busybox missing" >&2; exit 1; }

# Generate the tiny test.sqfs used by rc.init's loop/tiny-apk probes.
mkdir -p "$W/test-sqfs"
echo "TinyAlpine ephemeral extension" > "$W/test-sqfs/hello.txt"
mkdir -p "$OVERLAY_STAGE/usr/share/tinyalpine"
mksquashfs "$W/test-sqfs" "$OVERLAY_STAGE/usr/share/tinyalpine/test.sqfs" \
    -comp zstd -all-root -no-xattrs -processors 1 -noappend >/dev/null

# all-modules.sqfs: the full module tree (modules.alias/dep for modprobe) as a
# read-only SquashFS under lib/modules/<ver>, so coldplug can load drivers
# without unpacking them into RAM. firmware.sqfs (built below, once the guest
# root exists) holds lib/firmware. Both are mounted as extensions (lowerdirs),
# so they keep the standard layout; root.sqfs does not carry them.
mkdir -p "$W/out"
# Fail fast if bzImage and the module tree disagree (the Sprint 8 ISO shipped
# a kernel that did not match its modules).
verify_kernel_modules "$KERNEL_CONFIG" "$MODULES_DIR"
if [ -n "$MODULES_DIR" ] && [ -d "$MODULES_DIR" ]; then
    rm -rf "$W/all-modules"
    ver_dir=$(find "$MODULES_DIR" -mindepth 1 -maxdepth 1 -type d -print -quit | sed 's#.*/##')
    if [ -n "$ver_dir" ]; then
        mkdir -p "$W/all-modules/lib/modules"
        cp -a "$MODULES_DIR/$ver_dir" "$W/all-modules/lib/modules/$ver_dir"
        mksquashfs "$W/all-modules" "$W/out/all-modules.sqfs" -comp zstd \
            -all-root -no-xattrs -processors 1 -noappend >/dev/null
        echo "all-modules.sqfs: $(stat -c %s "$W/out/all-modules.sqfs") bytes ($ver_dir)"
    fi
fi

if [ -n "$ROOT" ]; then
    ROOT_SRC_DIR=
elif [ -n "$ROOT_DIR" ]; then
    ROOT_SRC_DIR="$ROOT_DIR"
    ROOT="$W/out/root.sqfs"
else
    mkdir -p "$W/guest-root"
    if [ -n "$MANGO" ]; then
        [ -x "$MANGO" ] || { echo "mango binary not executable: $MANGO" >&2; exit 1; }
        mkdir -p "$W/mango-build"; cp "$MANGO" "$W/mango-build/mango"
    fi
    TINYALPINE_SPRINT4="$W" TINYALPINE_GUEST_ROOT="$W/guest-root" \
        TINYALPINE_CORE_DIR="$CORE_DIR" TINYALPINE_DESKTOP_DIR="$DESKTOP_DIR" \
        bash "$REPO/scripts/sprint4-boot/assemble-guest-root.sh"
    ROOT_SRC_DIR="$W/guest-root"
    ROOT="$W/out/root.sqfs"
fi

# Split the firmware out of root.sqfs into firmware.sqfs (a separate
# read-only extension). Works for the assembled guest root and for
# --root-dir: the firmware directory is moved out of the tree and the root
# image is built afterwards from the remaining tree.
if [ -n "$ROOT_SRC_DIR" ]; then
    FIRMWARE_DIR="$ROOT_SRC_DIR/lib/firmware"
    if [ -d "$FIRMWARE_DIR" ] && [ -n "$(ls -A "$FIRMWARE_DIR" 2>/dev/null)" ]; then
        rm -rf "$W/firmware-image"
        mkdir -p "$W/firmware-image/lib"
        cp -a "$FIRMWARE_DIR" "$W/firmware-image/lib/firmware"
        # Extra single firmware files for specific hardware (e.g. the Intel
        # Centrino Wireless-N 105 of the reference laptop) without pulling a
        # whole vendor package into firmware.sqfs.
        if [ -n "$FIRMWARE_EXTRA" ]; then
            find "$FIRMWARE_EXTRA" -type f | while IFS= read -r fw; do
                rel=${fw#"$FIRMWARE_EXTRA"/}
                mkdir -p "$(dirname "$W/firmware-image/lib/firmware/$rel")"
                cp -f "$fw" "$W/firmware-image/lib/firmware/$rel"
                echo "firmware-extra: $rel"
            done
        fi
        mkdir -p "$W/out"
        mksquashfs "$W/firmware-image" "$W/out/firmware.sqfs" -comp zstd \
            -all-root -no-xattrs -processors 1 -noappend >/dev/null
        echo "firmware.sqfs: $(stat -c %s "$W/out/firmware.sqfs") bytes"
        # A source dir passed by the user is not modified: only the assembled
        # guest root is trimmed in place.
        if [ "$ROOT_SRC_DIR" = "$W/guest-root" ]; then
            rm -rf "$FIRMWARE_DIR"
        fi
    else
        echo "firmware.sqfs: no firmware in the root tree; skipped"
    fi
    mkdir -p "$W/out"
    if [ "$ROOT_SRC_DIR" = "$W/guest-root" ]; then
        mksquashfs "$ROOT_SRC_DIR" "$ROOT" -comp zstd -all-root -no-xattrs \
            -processors 1 -noappend >/dev/null
    elif [ -n "$ROOT_DIR" ]; then
        # The user's tree is not modified: exclude lib/firmware from root.sqfs
        # (it lives in firmware.sqfs) instead of deleting it.
        if [ -f "$W/out/firmware.sqfs" ]; then
            mksquashfs "$ROOT_DIR" "$ROOT" -comp zstd -all-root -no-xattrs \
                -processors 1 -noappend -e lib/firmware >/dev/null
        else
            mksquashfs "$ROOT_DIR" "$ROOT" -comp zstd -all-root -no-xattrs \
                -processors 1 -noappend >/dev/null
        fi
    fi
fi
[ -f "$ROOT" ] || { echo "root image not found: $ROOT" >&2; exit 1; }

if [ -n "$MODULES_DIR" ]; then
    for m in libata libahci ahci ata_piix usbcore usb-common ehci-hcd ehci-pci xhci-hcd xhci-pci usb-storage r8169; do
        f="$(find "$MODULES_DIR" -type f -name "$m.ko.zst" -print -quit || true)"
        if [ -z "$f" ]; then
            f="$(find "$MODULES_DIR" -type f -name "$m.ko" -print -quit || true)"
        fi
        if [ -n "$f" ]; then
            MODULES+=("$f")
        elif [ "$m" = "r8169" ]; then
            echo "build-unified-iso: WARNING: r8169 module not found under $MODULES_DIR; wired NIC support omitted" >&2
        fi
    done
fi

ISO_ARGS=(--kernel "$KERNEL" --init "$INIT_BIN" --busybox "$BUSYBOX"
          --root "$ROOT" --medium --kernel-config "$KERNEL_CONFIG"
          --out "$OUT_DIR" --scratch "$W/iso-build")
for e in "${EXTS[@]}"; do
    [ -f "$e" ] && ISO_ARGS+=(--extension "$e")
done
# all-modules/firmware ride along as extensions so they land in /ext of the ISO.
for extra in "$W/out/all-modules.sqfs" "$W/out/firmware.sqfs"; do
    [ -f "$extra" ] && ISO_ARGS+=(--extension "$extra")
done
for m in "${MODULES[@]}"; do
    ISO_ARGS+=(--module "$m")
done
[ -n "$ISO_NAME" ] && ISO_ARGS+=(--iso-name "$ISO_NAME")
[ -n "$CMDLINE_EXTRA" ] && ISO_ARGS+=(--cmdline-extra "$CMDLINE_EXTRA")
[ "$KEEP" = "1" ] && ISO_ARGS+=(--keep)

bash "$REPO/iso-builder/build-iso.sh" "${ISO_ARGS[@]}"
INNER_EOF

# Mount only what is needed and keep the host path mapping identical inside the
# container so absolute paths in the kernel/root work unchanged.
MOUNTS=()
declare -A SEEN_MOUNTS=()
add_mount() {
    local p="$1" d
    [ -n "$p" ] || return 0
    if [ -d "$p" ]; then d="$(cd "$p" && pwd -P)"; else d="$(cd "$(dirname "$p")" && pwd -P)"; fi
    [ -n "${SEEN_MOUNTS[$d]:-}" ] && return 0
    SEEN_MOUNTS[$d]=1
    MOUNTS+=(-v "$d:$d")
}
add_mount "$REPO"
add_mount "$SCRATCH"
add_mount "$OUT_DIR"
add_mount "$KERNEL_TARBALL"
add_mount "$KERNEL"
add_mount "$KERNEL_CONFIG"
add_mount "$INIT_BIN"
add_mount "$BUSYBOX"
add_mount "$CORE_DIR"
add_mount "$DESKTOP_DIR"
add_mount "$MANGO"
add_mount "$ROOT"
add_mount "$ROOT_DIR"
add_mount "$MODULES_DIR"
add_mount "$FIRMWARE_EXTRA"
for e in "${EXTS[@]}"; do add_mount "$e"; done
for m in "${MODULES[@]}"; do add_mount "$m"; done


EXT_ARGS=("${EXTS[@]}")
MODULE_ARGS=("${MODULES[@]}")

BUILDER_IMAGE="${TINYALPINE_BUILDER_IMAGE:-alpine:3.22}"
docker run --rm \
    "${MOUNTS[@]}" \
    -e HOME=/home/usb \
    -e TINYALPINE_MODE="${TINYALPINE_MODE:-desktop}" \
    -w "$REPO" \
    "$BUILDER_IMAGE" \
    sh -c 'command -v bash >/dev/null 2>&1 || apk add --no-cache bash >/dev/null; exec bash "$0" "$@"' \
        "$INNER" "$SCRATCH" "$REPO" \
        "$KERNEL" "$KERNEL_TARBALL" "$KERNEL_CONFIG" \
        "$INIT_BIN" "$BUSYBOX" "$CORE_DIR" "$DESKTOP_DIR" "$MANGO" \
        "$OVERLAY_STAGE" "$MODULES_DIR" "$ROOT" "$ROOT_DIR" "$OUT_DIR" "$KEEP" \
        "$ISO_NAME" "$CMDLINE_EXTRA" "$FIRMWARE_EXTRA" \
        "${#EXT_ARGS[@]}" "${EXT_ARGS[@]}" "${MODULE_ARGS[@]}"

echo "--- output ---"
ls -l "$OUT_DIR"
[ -f "$OUT_DIR"/*.sha256 ] && cat "$OUT_DIR"/*.sha256 || true
