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

mkdir -p /dev /media /ext
mount -t devtmpfs devtmpfs /dev 2>/dev/null || true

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

found=0
tries=0
while [ "$tries" -lt 30 ]; do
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
