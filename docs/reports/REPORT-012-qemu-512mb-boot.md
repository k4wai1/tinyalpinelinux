<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-012 — TinyAlpine en QEMU a 512 MB: arranque serie y MangoWC + foot

- **Rama:** `feat/sprint4-qemu-512mb`
- **Dominios:** B (kernel/init), C (desktop) y E (ISO/arranque)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `f010500` (merge de Sprint 3)
- **Estado:** ETAPA A y ETAPA B verificadas con QEMU/KVM y evidencia real a
  `-m 512M`. El arranque de la ISO se hace con kernel/initramfs directos e ISO
  como virtio-blk (§7.1); la ruta BIOS/isolinux del ISO no se ejercitó.

---

## 1. Resumen ejecutivo

Se ensambló la ISO híbrida en modo `--medium` (root SquashFS en el medio, no
en el initramfs) y se arrancó a **512 MB** con KVM:

- **ETAPA A (consola serie):** sin kernel panic; el init Rust monta ZRAM zstd,
  tmpfs, SquashFS+overlay, hace handover al `rc.init` de stage 2, ejecuta
  `tiny-sys`, `tiny-persist`, `tiny-apk`, `tiny-net` y prueba un montaje
  SquashFS efímero real con `test.sqfs` (`LOOP_SQUASHFS_OK`).
- **ETAPA B (MangoWC + foot):** DRM/KMS (`/dev/dri/card0`), evdev
  (`/dev/input/event0..4`), seatd (seat0) y MangoWC 0.19.15 + `tiny-panel` +
  `foot` arrancan. La captura **no es negra** y muestra el panel y la terminal.

Durante el sprint se corrigieron las causas reales de fallo (pivot_root sobre
rootfs, flag inexistente de seatd, falta de udevd para libinput, sintaxis de un
bind de MangoWC y una condición de carrera en la detección del socket Wayland).

---

## 2. Artefactos y hashes

| Artefacto | Bytes | SHA-256 |
|---|---:|---|
| `bzImage` (kernel 6.18.67-tinyalpine) | 8 238 080 | `4fbaf3bc58a65777a32e411c00c13566b6e2ceb71dc05fd4f5636d4b04887b8e` |
| `init` (Rust musl, stage2) | 465 136 | `520db0017afe498e581e83d837a197d9c7fc8ab5fc2f4c286cff0b0be6e696e4` |
| `busybox.static` | 1 034 152 | `f4da89750171ad460aba91b10594106f729ac0ea168de6f63ef9a2f47948a063` |
| `root.sqfs` (zstd, root del guest) | 104 042 496 | `10c4ebcaf558a2242454a875d8f8a806b2475e1ac79dcf38f957cdeb5dd9709a` |
| `initramfs.cpio.zst` (layout media) | 1 061 913 | `cda6212baef323a421efe86b6a3e5a391efe76df5dcdd4f2fb63449fd8738530` |
| `tinyalpine-tinyalpine.iso` | 119 537 664 | `4867fbc97da67c43a79239e52315c78acd9f1aa6500107d3034c3fe0e2d865e1` |

Manifiesto de la ISO (`iso/tinyalpine-tinyalpine.manifest.txt`):

```
mode         medium
cmdline      console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.ext=/ext/root.sqfs
xorriso      xorriso 1.5.6
mksquashfs   mksquashfs version 4.6.1 (2023/03/25)
grub         grub-mkstandalone (GRUB) 2.12
```

El kernel mantiene `CONFIG_ISO9660_FS=y`, `CONFIG_VIRTIO_NET=y`,
`CONFIG_DRM_VIRTIO_GPU=y`, `CONFIG_VIRTIO_INPUT=y`, `CONFIG_INPUT_KEYBOARD=y`,
`CONFIG_INPUT_MOUSE=y`, `CONFIG_DRM_FBDEV_EMULATION=y` y `CONFIG_FB=y`
(árbol de build `kernel-scratch/out/config-6.18.67-x86_64`).

---

## 3. Ensamblaje de la ISO

Extracción del kernel ya compilado (no se recompiló el kernel):

```sh
mkdir -p /home/usb/tmp/sprint4/iso-build
cd /home/usb/tmp/sprint4/iso-build
tar --zstd -xf /home/usb/tmp/sprint4/kernel-scratch/out/tinyalpine-kernel-6.18.67-x86_64.tar.zst
```

Reconstrucción del `init` (solo tras corregir `switch_root`):

```sh
cd /home/usb/tinyalpine-worktrees/feat-sprint4-qemu-512mb/core-rs
PATH=/home/usb/.cache/tinyalpine-rust/prefix-gnu/bin:$PATH \
CARGO_HOME=/home/usb/.cache/tinyalpine-rust/cargo \
CARGO_TARGET_DIR=/home/usb/tmp/sprint4/target-core CARGO_BUILD_JOBS=1 \
  cargo build --release --locked --offline \
    --target x86_64-unknown-linux-musl --bin init
```

`root.sqfs` reconstruido desde `guest-root/` con mksquashfs (zstd):

```sh
mksquashfs /home/usb/tmp/sprint4/guest-root \
  /home/usb/tmp/sprint4/out/root.sqfs \
  -noappend -comp zstd -Xcompression-level 19 -b 131072 \
  -all-root -no-xattrs -no-progress -processors 1 \
  -mkfs-time 1735689600 -all-time 1735689600
```

ISO en modo `--medium` (el root SquashFS queda en `/ext` de la ISO, no en el
initramfs; así el guest no copia ~100 MB a RAM):

```sh
iso-builder/build-iso.sh \
  --kernel  /home/usb/tmp/sprint4/iso-build/boot/bzImage \
  --init    /home/usb/tmp/sprint4/target-core/x86_64-unknown-linux-musl/release/init \
  --busybox /home/usb/tmp/sprint4/artifacts/busybox.static \
  --root    /home/usb/tmp/sprint4/out/root.sqfs \
  --medium \
  --kernel-config /home/usb/tmp/sprint4/kernel-scratch/out/config-6.18.67-x86_64 \
  --keep
```

Las herramientas del ISO builder (xorriso, syslinux, grub, mtools,
squashfs-tools) no están en el host; el comando se ejecutó dentro del chroot
Alpine `/home/usb/tmp/sprint4/alpine-root` (`unshare -Urmpf` + `chroot`, con
`/home/usb` rbind). Salida real: `ISO total 119537664 B`, `mode medium`,
`El Torito: BIOS (1) + UEFI (1) entries present`.

---

## 4. ETAPA A — consola serie a 512 MB

Comando real (ISO como virtio-blk, kernel/initramfs directos; ver §7.1):

```sh
timeout 120 qemu-system-x86_64 -machine q35 -cpu host -enable-kvm -smp 2 -m 512 \
  -kernel /home/usb/tmp/sprint4/iso-build/boot/bzImage \
  -initrd /home/usb/tmp/sprint4/iso-build/boot/initramfs.cpio.zst \
  -append "console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.ext=/ext/root.sqfs" \
  -drive file=/home/usb/tmp/sprint4/iso/tinyalpine-tinyalpine.iso,format=raw,if=virtio,readonly=on \
  -display none \
  -serial file:/home/usb/tmp/sprint4/evidence/ta-serial-a.log \
  -monitor unix:/home/usb/tmp/sprint4/ta-mon.sock,server,nowait \
  -no-reboot -net none
```

Salida real (`evidence/ta-serial-a.log`), extracto:

```
tinyalpine: boot medium mounted at /media, /ext ready
<6>tinyalpine-init: starting TinyAlpine early init
<6>tinyalpine-init: zram zram1 comp_algorithm: [zstd]
<6>tinyalpine-init: zram swap enabled on /dev/zram1 (124993536 bytes)
<6>tinyalpine-init: zram ready: /dev/zram1
<6>tinyalpine-init: 1 extension(s) configured
<6>tinyalpine-init: mounted /ext/root.sqfs on /run/tinyalpine/lower/00-root via /dev/loop0
<6>tinyalpine-init: overlay options: lowerdir=/run/tinyalpine/lower/00-root,upperdir=/run/tinyalpine/upper,workdir=/run/tinyalpine/work
<6>tinyalpine-init: switch root complete
<6>tinyalpine-init: exec real init /sbin/init
<6>tinyalpine-init: TinyAlpine init stage2: root already composed, handing over
<6>tinyalpine-init: exec stage2 init /etc/tinyalpine/rc.init
```

ZRAM y memoria en reposo (consola serie, PID 1 = shell de stage 2):

```
--- zramctl ---
NAME       ALGORITHM DISKSIZE  DATA COMPR TOTAL STREAMS MOUNTPOINT
/dev/zram1 zstd        119.2M    4K   58B   20K         [SWAP]
--- free -m ---
              total        used        free      shared  buff/cache   available
Mem:            477          21         445           2          11         444
Swap:           119           0         119
```

Prueba real de SquashFS efímero y cierre:

```
--- ephemeral SquashFS loop mount test ---
loop device: /dev/loop1
TinyAlpine ephemeral SquashFS loop-mount OK
LOOP_SQUASHFS_OK
...
===== text console boot verified =====
BOOT_TEXT_OK
[    2.703610] reboot: Power down
```

`QEMU` terminó con código 0 (poweroff limpio), sin líneas de kernel panic.
`tiny-sys zram`, `tiny-persist --help`, `tiny-apk --help` y `tiny-net status`
se ejecutaron realmente (este último reporta `iw` ausente, esperado sin
utilidades wireless).

---

## 5. ETAPA B — MangoWC + foot a 512 MB

Comando real:

```sh
qemu-system-x86_64 -machine q35 -cpu host -enable-kvm -smp 2 -m 512 \
  -kernel /home/usb/tmp/sprint4/iso-build/boot/bzImage \
  -initrd /home/usb/tmp/sprint4/iso-build/boot/initramfs.cpio.zst \
  -append "console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 tinyalpine.ext=/ext/root.sqfs tinyalpine.desktop=1" \
  -drive file=/home/usb/tmp/sprint4/iso/tinyalpine-tinyalpine.iso,format=raw,if=virtio,readonly=on \
  -vga virtio -device virtio-keyboard-pci -device virtio-mouse-pci \
  -display none \
  -serial file:/home/usb/tmp/sprint4/evidence/tb-serial-a.log \
  -monitor unix:/home/usb/tmp/sprint4/tb-mon.sock,server,nowait \
  -no-reboot -net none
```

La captura se hace con `screendump` por el monitor y se convierte a PNG
(`pnmtopng`). El host tiene `DISPLAY=:0`, pero se usó captura headless para una
evidencia determinista.

### 5.1 DRM/KMS, evdev y seatd

```
--- DRM/KMS devices ---
crw-rw---- 1 root video 226,   0 card0
crw-rw-rw- 1 root root  226, 128 renderD128
--- evdev input devices ---
crw-rw---- 1 root input 13, 64 event0
crw-rw---- 1 root input 13, 65 event1
crw-rw---- 1 root input 13, 66 event2
crw-rw---- 1 root input 13, 67 event3
crw-rw---- 1 root input 13, 68 event4
WAYLAND_DISPLAY=wayland-0
```

```
seatd.log:
00:00:00.000 [INFO] [seatd/seat.c:48] Created VT-bound seat seat0
00:00:00.000 [INFO] [seatd/seatd.c:194] seatd started
00:00:03.771 [INFO] [seatd/server.c:145] New client connected (pid: 112, uid: 0, gid: 0)
00:00:03.771 [INFO] [seatd/seat.c:248] Added client 1 to seat0
00:00:03.771 [INFO] [seatd/seat.c:584] Opened client 1 on seat0
```

MangoWC arranca con renderer software (`MESA-EGL: ... falling back to
kms_swrast`); el panel y la terminal se componen por KMS con pixman.

### 5.2 Memoria con MangoWC

RSS de los procesos (kB) y `free -m` tomados por `rc.init` con la sesión viva:

```
mango[112]:      VmRSS:  145316 kB
tiny-panel[275]: VmRSS:     632 kB
foot[281]:       VmRSS:   11980 kB
--- free -m (desktop) ---
              total        used        free      shared  buff/cache   available
Mem:            477          72          48          41         357         353
Swap:           119           0         119
```

Comparación honesta: en reposo (consola serie) `used` = 21 MB; con MangoWC
`used` = 72 MB y `available` = 353 MB. La suma de VmRSS no equivale a `used`
porque buena parte son páginas compartidas/file-backed. El swap zram (119 MB)
no se usó.

### 5.3 Captura

- Ruta: `/home/usb/tmp/sprint4/evidence/tb-shot-01.png` (y `tb-shot-02.png`).
- Métricas: `1280x800`, `colors=222`, `mean=0.0709433` (no negra) en ambas.
- Contenido visible: barra superior de `tiny-panel` (logo TinyAlpine, botones
  `rust`/`docker`/`opencode`, `TinyAlpine desktop`, `Apps`, `Persist`) y una
  ventana `foot` con:

```
TinyAlpine foot running on MangoWC
Linux tinyalpine 6.18.67-tinyalpine #1 SMP PREEMPT_DYNAMIC 2025-01-01 00:00:00 UTC
```

Las dos capturas, separadas 5 s, son idénticas (misma composición estable).

---

## 6. Fixes aplicados

1. **`pivot_root` sobre initramfs (EINVAL).** El initramfs es `rootfs`; Linux
   no permite `pivot_root` sobre él. Síntoma real:
   `fatal: switch root: Invalid argument (os error 22)`. Fix en
   `core-rs/src/bin/init.rs`: `MS_REC|MS_PRIVATE` sobre `/` y luego
   `mount --move /newroot /` + `chroot(".")`, con `pivot_root` solo como
   fallback. Resultado: `switch root complete` + `exec real init /sbin/init`.
2. **Handover a stage 2.** Tras componer el root, se escribe
   `/run/tinyalpine/booted`; el `/sbin/init` (mismo binario Rust) detecta el
   marcador y ejecuta `/etc/tinyalpine/rc.init`.
3. **seatd.** Alpine seatd 0.9.1 no acepta `-s`; `rc.init` lo pasaba y seatd
   salía con `unrecognized option: s`, por lo que libseat fallaba con
   `Backend 'seatd' failed to open seat: No such file or directory`. Fix:
   `seatd -g root` (socket por defecto `/run/seatd.sock`) y espera activa del
   socket.
4. **libinput sin dispositivos.** `libinput initialization failed, no input
   devices`: wlroots enumera `/dev/input` vía udev y no había `udevd`. Fix:
   añadir `eudev` + `libinput-udev` al guest root y arrancar
   `/sbin/udevd --daemon` + `udevadm trigger` + `udevadm settle` antes de
   MangoWC. Resultado: `event0..event4` y compositor estable.
5. **Sintaxis de bind de MangoWC.** `bind=SUPER+TAB,toggleworkspaceoverview,all`
   se parseaba como mods `SUPER+TAB`, tecla `toggleworkspaceoverview` y
   dispatch `all`. Fix: `bind=SUPER,Tab,toggleworkspaceoverview,all`, igual que
   `assets/config.conf` de upstream. Desaparecen los errores de configuración.
6. **Detección de sesión lista.** Un socket Wayland podía aparecer justo antes
   de que el compositor abortara, produciendo un falso `DESKTOP_READY`. Ahora
   `rc.init` exige que la sesión siga viva y el socket exista 1 s después.

---

## 7. Limitaciones honestas

1. **Arranque sin `-cdrom`.** El kernel tiene `CONFIG_ATA=m`,
   `CONFIG_SATA_AHCI=m` y `CONFIG_ATA_PIIX=m`, y el initramfs `--medium` no
   incluye módulos. Por eso un `-cdrom` (IDE/SATA) no es visible para el guest.
   La ISO se adjuntó como virtio-blk (`CONFIG_VIRTIO_BLK=y`) y se arrancaron
   kernel+initramfs directamente; `init-media.sh` monta `/dev/vda` como
   ISO9660 y enlaza `/ext`. **La ruta BIOS/isolinux/GRUB del ISO no se
   ejercitó en QEMU.** Pendiente: empaquetar `ahci`/`libahci`/`libata`
   (y `pata`) en el initramfs o compilarlos dentro del kernel.
2. **Sin aceleración GPU.** `eglInitialize` falla (DRI2) y MangoWC cae a
   `kms_swrast` (software). Funciona a 512 MB, pero no hay GL de hardware.
3. **Captura headless.** Se usó `screendump` del monitor con `-display none`
   en lugar de `-display gtk`, aunque `DISPLAY=:0` existe en el host.
4. **Avisos no fatales:** `udevd: specified group 'render' unknown` (no hay
   grupo `render` en el root mínimo; `renderD128` es 0666) y
   `tiny-net: iw: No such file or directory` (sin herramientas wireless).
5. **Sin prueba de estrés.** El guest a 512 MB queda holgado (72 MB usados con
   MangoWC) pero no se sometió a carga (varias apps, navegador). El swap zram
   zstd (119 MB) quedó sin usar.
6. El `init` de stage 2 (`rc.init`) y los arneses viven en
   `scripts/sprint4-boot/`; falta integrarlos en el flujo de staging canónico
   del root si se desea que `build-iso.sh` los consuma directamente.

---

## 8. Reproducibilidad

Añadidos en `scripts/sprint4-boot/`:

- `rc.init` — stage 2 (montajes, zram, tools, prueba SquashFS, MangoWC/foot).
- `assemble-guest-root.sh` — receta del guest root (Alpine 3.22 + `eudev` +
  `libinput-udev` + binarios TinyAlpine). No se re-ejecutó de extremo a extremo
  en esta sesión; el guest real se armó con el flujo Docker/`apk --root` y se
  le añadió `eudev` con `apk --root ... add eudev`.
- `run-text-512mb.sh` — ETAPA A.
- `run-desktop-512mb.sh` — ETAPA B con captura PNG.
- `README.md` — comandos exactos y la nota sobre ATA/`-cdrom`.

Evidencia en `/home/usb/tmp/sprint4/evidence/`:

- `ta-serial-a.log` (ETAPA A), `tb-serial-a.log` (ETAPA B)
- `tb-shot-01.png`, `tb-shot-02.png` (1280x800, 222 colores)
- ISO y manifiesto en `/home/usb/tmp/sprint4/iso/`.
