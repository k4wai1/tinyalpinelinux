# iso-builder/ — hybrid BIOS/UEFI ISO assembler

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

`build-iso.sh` assembles the official TinyAlpine image from independently
built pieces. It does not compile the kernel or the Rust init; it validates
them and wires them into a bootable medium.

```
bzImage (kernel/build.sh) ─┐
core-rs init (musl) ───────┤
busybox ───────────────────┼──► build-initramfs.sh ──► initramfs.cpio.zst
root.sqfs + extensions ────┘                          │
                                                        ▼
isolinux (BIOS) + GRUB EFI + isohybrid MBR ──► xorriso ──► tinyalpine.iso
```

## Requirements

Build host tools (all available in `alpine:3.22`):

```sh
apk add bash xorriso syslinux grub grub-efi mtools dosfstools squashfs-tools \
        cpio zstd file binutils coreutils
```

- `xorriso` ≥ 1.5 (hybrid MBR/GPT + El Torito)
- `syslinux` (`isolinux.bin`, `ldlinux.c32`, `isohdpfx.bin`)
- `grub-mkstandalone` + `x86_64-efi` modules
- `mtools` + `dosfstools` for the EFI FAT image
- `mksquashfs` only when `--root-dir` is used

Inputs:

- `--kernel`: `bzImage` from `kernel/build.sh` (REPORT-003). The script checks
  the `0x55AA` boot signature and the `HdrS` header at `0x202`.
- `--init`: static musl core-rs `init` (REPORT-004).
- `--busybox`: busybox for the emergency shell / media pre-init. Dynamic musl
  builds are supported and their loader/libs are copied; glibc is refused.
- `--root` or `--root-dir`: the root SquashFS module (must contain `/sbin/init`).
- `--extension`: additional SquashFS layers, lowest priority first.
- `--kernel-config`: optional but recommended; the builder asserts the
  kernel invariants (`SQUASHFS`, `OVERLAY_FS`, `LOOP`, `ZRAM`, `RD_ZSTD`,
  `TMPFS`, `DEVTMPFS`) and ISO9660 for `--medium`.

## Extension placement

**Embedded (default).** Root and extra images are copied into the initramfs
under `/ext`, so the unmodified core-rs init can mount them. Simple and
self-contained, but the kernel decompresses the cpio into RAM; the builder
refuses more than 128 MiB by default (`--allow-large-embed` overrides). Use it
for the base root and small layers.

**Medium (`--medium`).** Images stay on the ISO under `/ext`. A tiny busybox
pre-init (`initramfs/init-media.sh`) finds the medium (ISO9660), bind-mounts
`/media/ext` to `/ext`, then executes the core-rs init, which performs early
ZRAM setup and overlay composition. This keeps large extensions out of RAM.
It requires `CONFIG_ISO9660_FS=y` in the kernel (REPORT-003 currently builds it
as a module `=m`, so embedded mode or a kernel rebuild is required today).

## Usage

```sh
iso-builder/build-iso.sh \
  --kernel /var/tmp/tinyalpine-kernel/out/stage/boot/bzImage \
  --init  /var/tmp/tinyalpine-build/init \
  --busybox /sbin/busybox \
  --root  /tmp/tinyalpine-ext-out/base.sqfs \
  --extension /tmp/tinyalpine-ext-out/tinyalpine-docker-28.3.3-r5.sqfs \
  --kernel-config /var/tmp/tinyalpine-kernel/out/config-6.18.67-x86_64 \
  --out /var/tmp/tinyalpine-iso
```

Other options: `--check` (static readiness and input validation), `--medium`,
`--volume-id`, `--max-embed-bytes`, `--keep`, `--clean`. A `--volume-id` must
be 1-32 printable ASCII characters without `/` or a leading `-`; its output
filename is slugified and its GRUB label is escaped.

Outputs in `--out`:

- `tinyalpine-tinyalpine.iso` (BIOS+UEFI hybrid)
- `tinyalpine-tinyalpine.iso.sha256`
- `tinyalpine-tinyalpine.manifest.txt` (input hashes, cmdline, tool versions)

## What is verified (fail-closed)

1. Kernel is a bootable x86 bzImage (`55AA`, `HdrS`).
2. Init is an executable x86-64 ELF; busybox runs.
3. Every SquashFS image has the `hsqs` magic.
4. Kernel config invariants (when provided); ISO9660 for `--medium`.
5. Initramfs is zstd (`28 B5 2F FD`) and contains `init`, `bin/busybox` and
   the expected `/ext` images.
6. GRUB EFI output is an `MZ` executable; the FAT image contains
   `EFI/BOOT/BOOTX64.EFI`. The generated `grub.cfg` is checked (and
   `grub-script-check`-compatible) to contain
   `search --no-floppy --set=tiny_root --file /boot/bzImage`, because
   `grub-mkstandalone` hardcodes `prefix=(memdisk)/boot/grub`.
7. Final ISO has the ISO9660 signature at `0x8001`, the hybrid MBR `55AA`
   signature, the required `/boot/*` files, and **one** El Torito BIOS entry
   plus **one** UEFI entry (checked separately). `grub.cfg` and `efi.img` are
   extracted from the ISO and re-validated. Any missing check aborts the build.

## Layout on the medium

```
/boot/bzImage
/boot/initramfs.cpio.zst
/boot/grub/grub.cfg
/boot/efi.img                     FAT image with EFI/BOOT/BOOTX64.EFI
/isolinux/isolinux.bin            BIOS El Torito
/isolinux/ldlinux.c32
/isolinux/isolinux.cfg
/ext/*.sqfs                       only with --medium
```

The kernel command line is generated:

```text
console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 printk.devkmsg=on
tinyalpine.ext=/ext/<root>.sqfs [tinyalpine.ext=/ext/<extra>.sqfs ...]
```

## Writing a USB stick

Use `kernel/make-usb.sh` (12 fail-closed checks, typed confirmation, optional
`--verify`). The hybrid MBR/GPT image boots from USB on BIOS and UEFI firmware.

## Tests

`iso-builder/tests/run-tests.sh` runs the syntax, El Torito, volume-id,
static BIOS+UEFI coherence and missing-tool fail-closed tests. Add
`--with-qemu` (and set `TA_TEST_ISO` to a real image) to attempt a headless
BIOS/UEFI boot; without `qemu-system-x86_64` and OVMF the suite reports an
explicit skip (rc=77), not a pass. See REPORT-010 for the exact commands.

## Limitations

- A real firmware boot needs `qemu-system-x86_64`, OVMF and an assembled ISO.
  This host has none of them, so the suite performs static coherence checks
  and skips the boot with an explicit message (rc=77). REPORT-010 contains the
  reproducible BIOS and UEFI command lines.
- `--scratch`/`--clean` only accept absolute subdirectories of `/tmp`,
  `/var/tmp`, `$TMPDIR` or `$HOME`. `/`, `/etc`, exact `/tmp`, symlinks and
  relative paths abort with rc=2 before any `rm -rf`.
- If `--busybox` or `--init` are dynamically linked against musl, run the
  builder on a musl host/container (the recommended `alpine:3.22` image) so
  `ldd` can resolve and copy the loader. A static busybox works anywhere.
- `--medium` depends on built-in ISO9660. The current REPORT-003 kernel has
  `CONFIG_ISO9660_FS=m`; use embedded mode until the kernel is rebuilt with
  `=y` or the module is packed into the initramfs.
- Secure Boot is not signed. UEFI firmware must allow the unsigned
  `BOOTX64.EFI` or trust it manually.
- The root SquashFS must provide a real `/sbin/init`; the ISO builder does not
  fabricate a userland.
