<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Sprint 4 — 512 MB QEMU boot harness

Reproducible helpers used to validate the TinyAlpine medium ISO at
`-m 512M`, both on the serial console (ETAPA A) and with MangoWC + foot
(ETAPA B). The full evidence, hashes and limitations live in
`docs/reports/REPORT-012-qemu-512mb-boot.md`.

## Layout

| File | Purpose |
|---|---|
| `rc.init` | Guest stage-2 init (PID 1 shell) installed at `/etc/tinyalpine/rc.init` inside the root SquashFS. Brings up zram/tmpfs, runs the core-rs tools, proves an ephemeral SquashFS loop mount and, with `tinyalpine.desktop=1`, starts seatd + MangoWC + foot. |
| `run-text-512mb.sh` | ETAPA A harness: direct kernel/initramfs boot, ISO as virtio-blk, serial log. |
| `run-desktop-512mb.sh` | ETAPA B harness: `-vga virtio` + virtio input, waits for `DESKTOP_READY`, screendumps via the QEMU monitor and converts to PNG. |
| `assemble-guest-root.sh` | Reference recipe for the guest root (Alpine packages incl. `eudev`, TinyAlpine binaries, `rc.init`, busybox applets). Run inside Alpine 3.22. |

## Inputs

The scripts expect a work directory (default `/home/usb/tmp/sprint4`,
override with `TINYALPINE_SPRINT4`) containing:

```
iso-build/boot/bzImage             # extracted from the kernel tar.zst
iso-build/boot/initramfs.cpio.zst  # extracted from the built ISO
iso/tinyalpine-tinyalpine.iso      # medium-mode ISO
evidence/                          # logs and screenshots
```

## Assemble the ISO (medium mode)

`--medium` keeps the ~100 MB root SquashFS on the ISO instead of embedding it
in the initramfs, so the guest does not copy it into RAM at 512 MB. Medium mode
requires `CONFIG_ISO9660_FS=y` (enforced by `build-iso.sh --kernel-config`).

```sh
iso-builder/build-iso.sh \
  --kernel "$W/iso-build/boot/bzImage" \
  --init   "$W/target-core/x86_64-unknown-linux-musl/release/init" \
  --busybox "$W/artifacts/busybox.static" \
  --root   "$W/out/root.sqfs" \
  --medium \
  --kernel-config "$W/kernel-scratch/out/config-6.18.67-x86_64"
```

The ISO builder needs xorriso, syslinux, grub, mtools and squashfs-tools; on
this host they live in the Alpine build chroot.

## Guest root (root.sqfs)

`root.sqfs` is the SquashFS of the guest tree assembled by
`assemble-guest-root.sh` (Alpine 3.22 packages + TinyAlpine binaries +
`rc.init`). `eudev` and `libinput-udev` are mandatory: wlroots' libinput
backend enumerates `/dev/input` through the udev database, so a running
`udevd` is started by `rc.init` before MangoWC.

```sh
mksquashfs "$GR" "$W/out/root.sqfs" \
  -noappend -comp zstd -Xcompression-level 19 -b 131072 \
  -all-root -no-xattrs -no-progress -processors 1
```

## Boot

```sh
scripts/sprint4-boot/run-text-512mb.sh
scripts/sprint4-boot/run-desktop-512mb.sh
```

## Why direct kernel boot instead of `-cdrom`

The 6.18.67 kernel is built with `CONFIG_ATA=m`, `CONFIG_SATA_AHCI=m` and
`CONFIG_ATA_PIIX=m`, while the medium initramfs ships no modules. A QEMU
`-cdrom` (IDE/SATA) is therefore invisible to the guest. The harnesses attach
the ISO as a virtio-blk disk (`CONFIG_VIRTIO_BLK=y`) and boot the kernel and
initramfs directly; `iso-builder/initramfs/init-media.sh` then mounts
`/dev/vda` as ISO9660 and binds `/ext` for the Rust init. Booting the same ISO
through BIOS/GRUB on real hardware still needs the ATA/AHCI drivers available
to the initramfs (follow-up).
