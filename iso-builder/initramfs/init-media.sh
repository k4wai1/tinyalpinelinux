#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# init-media.sh - pre-init that mounts the boot medium, then hands over to
# the core-rs init (which sets up early ZRAM zstd and the overlay root).
#
# The kernel must have ISO9660 built in (CONFIG_ISO9660_FS=y) or the module
# available in this initramfs. build-iso.sh enforces that in --medium mode.

PATH=/bin:/sbin:/usr/bin:/usr/sbin
export PATH

mkdir -p /dev /media /ext /proc
mount -t devtmpfs devtmpfs /dev 2>/dev/null || true
mount -t proc proc /proc 2>/dev/null || true

# Optional loopback boot: GRUB can load this ISO from an existing partition
# (e.g. /boot/tinyalpine/) and pass iso_file=/path/to/tinyalpine.iso. The
# direct /dev/sdX and /dev/sr0 detection below is unchanged for dd'd media.
iso_file=
if [ -r /proc/cmdline ]; then
    for arg in $(cat /proc/cmdline); do
        case "$arg" in
            iso_file=*) iso_file="${arg#iso_file=}" ;;
        esac
    done
fi
# Normalise a relative iso_file= to an absolute path inside the partition.
case "$iso_file" in
    ""|/*) ;;
    *) iso_file="/$iso_file" ;;
esac

# Load any bundled kernel modules. The Sprint 4 kernel has ATA/AHCI as modules
# (=m), so /dev/sr0 only appears after libata/libahci/ahci are loaded. Modules
# are flat in /lib/modules/tinyalpine and loaded with explicit insmod paths;
# several passes resolve dependency order (libata before libahci before ahci)
# without needing modprobe/modules.dep.
load_modules() {
    moddir=/lib/modules/tinyalpine
    [ -d "$moddir" ] || return 0
    pass=0
    while [ "$pass" -lt 6 ]; do
        for mod in "$moddir"/*.ko; do
            [ -e "$mod" ] || continue
            if insmod "$mod" 2>/dev/null; then
                rm -f "$mod"
            fi
        done
        set -- "$moddir"/*.ko
        if [ -e "$1" ]; then pending=$#; else pending=0; fi
        [ "$pending" -eq 0 ] && break
        pass=$((pass + 1))
    done
    if [ "$pending" -ne 0 ]; then
        echo "tinyalpine: $pending kernel module(s) could not be loaded" >&2
        for mod in "$moddir"/*.ko; do
            [ -e "$mod" ] && echo "  $mod" >&2
        done
    fi
}
load_modules

# attach_iso_file: mount the partition that holds $iso_file, attach the file
# to a read-only loop device and mount its ISO9660 tree at /media.
attach_iso_file() {
    [ -n "$iso_file" ] || return 1
    mkdir -p /host
    for part in /dev/sd?[0-9]* /dev/vd?[0-9]* /dev/nvme?n?p[0-9]*; do
        [ -b "$part" ] || continue
        mounted=0
        for fstype in ext4 ext2 vfat; do
            if mount -t "$fstype" -o ro "$part" /host 2>/dev/null; then
                mounted=1
                break
            fi
        done
        [ "$mounted" -eq 1 ] || continue
        if [ -f "/host$iso_file" ]; then
            loop="$(losetup -f 2>/dev/null || true)"
            [ -n "$loop" ] || loop=/dev/loop0
            if losetup -r "$loop" "/host$iso_file" 2>/dev/null; then
                if mount -t iso9660 -o ro "$loop" /media 2>/dev/null && [ -d /media/ext ]; then
                    echo "tinyalpine: iso_file=$iso_file via $loop" >&2
                    return 0
                fi
                umount /media 2>/dev/null || true
                losetup -d "$loop" 2>/dev/null || true
            fi
        fi
        umount /host 2>/dev/null || true
    done
    return 1
}

found=0
if [ -n "$iso_file" ]; then
    attach_iso_file && found=1
fi
tries=0
while [ "$found" -ne 1 ] && [ "$tries" -lt 30 ]; do
    for dev in /dev/sr0 /dev/sr1 /dev/sda /dev/sdb /dev/sdc /dev/vda; do
        [ -b "$dev" ] || continue
        if mount -t iso9660 -o ro "$dev" /media 2>/dev/null; then
            if [ -d /media/ext ]; then
                found=1
                break
            fi
            umount /media 2>/dev/null || true
        fi
    done
    [ "$found" -eq 1 ] && break
    tries=$((tries + 1))
    sleep 1
done

if [ "$found" -ne 1 ]; then
    echo "tinyalpine: boot medium with /ext not found; dropping to shell" >&2
    exec /bin/sh
fi

if ! mount -o bind /media/ext /ext 2>/dev/null; then
    echo "tinyalpine: cannot bind /media/ext to /ext; dropping to shell" >&2
    exec /bin/sh
fi

echo "tinyalpine: boot medium mounted at /media, /ext ready" >&2
exec /usr/lib/tinyalpine/init
