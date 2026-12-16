# REPORT-STAGE-01-KERNEL-ZRAM

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

- Rama: `feat/stage-01-modular-kernel-zram`
- Fecha: 2026-12-16
- Licencia: GPL-3.0-or-later (el proyecto es GPL-3.0-or-later; el prompt de la
  etapa pedía `GPL-2.0-only`, incompatible con la base existente y por tanto no
  aplicado)

## Alcance

1. Kernel 100 % modular salvo lo indispensable para arrancar.
2. ZRAM por defecto (zstd, 50 % de la RAM) con prioridad de swap alta.
3. Coldplug selectivo por modalias PCI/USB con perfiles `server`/`desktop` y
   exclusiones de usuario.

## Kernel (`kernel/configs/tinyalpine.config`)

- Se mantienen incorporados (`=y`) solo: buses base (`PCI`, `VIRTIO`,
  `VIRTIO_PCI`, `VIRTIO_BLK`), `tmpfs`, `squashfs` (zstd), `overlayfs`, `loop`,
  `devtmpfs`, zram (zstd), consola (`VT`, `SERIAL_8250_CONSOLE`), cgroups v2
  (`MEMCG`) y namespaces.
- Pasaron a módulo (`=m`): netfilter/nftables/bridge/veth/tun, USB
  (`USB`, `EHCI`, `XHCI`, `STORAGE`, `HID`), SATA/AHCI/NVMe, tarjetas de red
  (E1000/E1000E/R8169/virtio_net), GPU virtio, audio ALSA/HDA/USB, Wi-Fi
  (cfg80211/mac80211 + drivers), CIFS/NFS/FUSE.
- Los `.ko` (zstd) viajan en el árbol de módulos del kernel artifact con
  `modules.dep`/`modules.alias` generados por `depmod`.

## ZRAM (`core-rs/src/bin/init.rs`)

- Antes ya se hacía `modprobe`-free `hot_add` + `comp_algorithm=zstd` +
  `swapon` antes de extensiones/servicios. Cambios:
  - tamaño = 50 % de `MemTotal` (antes 25 %), mismos topes y alineación.
  - `swapon` con `SWAP_FLAG_PREFER | 100` para que zram gane a cualquier swap de disco.
  - prefiere `/dev/zram0` si está libre (antes `hot_add` daba `zram1`).
  - test actualizado (`zram_size_is_half_capped_and_aligned`, 15 tests OK).

## Coldplug y exclusiones (`core-rs/src/coldplug.rs`)

- Recorre `/sys/bus/{pci,usb}/devices/*/modalias`, resuelve el driver con
  `modprobe -R` y lo carga con `modprobe` solo si el perfil lo permite.
- `server`: almacenamiento, HID y Ethernet (clase PCI `0x02`). Sin Wi-Fi, DRM,
  audio, Bluetooth ni módulos de contenedores.
- `desktop`: además Wi-Fi y DRM. Audio/Bluetooth extras siguen apagados.
- Perfil: `tinyalpine.mode=server|desktop` en cmdline, luego
  `/etc/tinyalpine/mode`, por defecto `server`.
- `/etc/modprobe.d/tinyalpine-blacklist.conf` y
  `/etc/tinyalpine/module-exclusions.conf` (línea = módulo o prefijo `*`) se
  aplican en el coldplug y en `modprobe-ta`, wrapper de carga bajo demanda.
- El árbol de módulos y el firmware se enlazan desde las capas SquashFS ya
  montadas en `/run/tinyalpine/lower` (no se descomprime nada en RAM).

## Imágenes

- `build-unified-iso.sh` genera `all-modules.sqfs` (árbol de módulos completo)
  y `firmware.sqfs` (`/lib/firmware`) y los añade a `/ext` de la ISO.

## Validación

- `cargo test --bin init`: 17 passed (coldplug, alias matching, zram, swap).
- `sh -n` de `rc.init`, `modprobe-ta`; `bash -n` de `build-unified-iso.sh` y
  `kernel/build.sh`.
- `modprobe-ta` probado con `i915`/`snd*` (bloqueados) y `r8169` (permitido).
- Kernel compilado en GitHub Actions (este host de 2 CPU tarda horas); la
  prueba QEMU + KVM (`-m 256M`, modo server) y la auditoría del revisor se
  añaden a este informe cuando el kernel modular esté disponible.
