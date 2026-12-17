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
  - test actualizado (`zram_size_is_half_capped_and_aligned`; 17 tests OK).

## Coldplug y exclusiones (`core-rs/src/coldplug.rs`)

- Recorre `/sys/bus/{pci,usb}/devices/*/modalias`, resuelve el driver con un
  glob en Rust sobre `modules.alias` (`resolve_modalias`, sin depender de
  `modprobe -R`) y lo carga con `modprobe` solo si el perfil lo permite.
- `server`: almacenamiento, HID y Ethernet (drivers de la familia de tarjetas
  de red cableadas, p. ej. `r8169`, `e1000`). Sin Wi-Fi, DRM,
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
- CI `49941764333` verde (kernel modular, MangoWC, rust, ISO con
  `all-modules.sqfs`).

### QEMU + KVM (`-m 256M`, `tinyalpine.mode=server`, ISO del CI)

Log serie real (extracto):

```
zram zram0 comp_algorithm: [zstd]
zram swap enabled on /dev/zram0 (119095296 bytes)
coldplug: linked 15 module entries into /lib/modules/6.18.67-tinyalpine
coldplug: firmware from /run/tinyalpine/lower/01-root/lib/firmware
coldplug: loaded ahci for pci:v00008086d00002922sv00001AF4sd00001100bc01sc06i01
coldplug[server]: 6 devices, 1 modules loaded, 0 skipped, 0 exclusions, 3144 aliases
WIFI_DISABLED: mode=server
SOUND_DISABLED: mode=server
/dev/zram0 zstd        113.6M   4K   58B   20K         [SWAP]
module tree: /lib/modules/6.18.67-tinyalpine/
have modules.alias (3145 lines)
have modules.dep (189 lines)
LSDMOD_ABSENT: snd
LSDMOD_ABSENT: bluetooth
LSDMOD_ABSENT: drm
LSDMOD_ABSENT: bridge
LSDMOD_ETHERNET_OK
EXCLUSION_BLOCKED
SMOKE_DONE
```

- zram0 activo con zstd (~50 % de la RAM visible del guest).
- Árbol de módulos disponible vía las capas SquashFS (0 MB descomprimidos).
- Modo server: sin `snd*`, `bluetooth`, `drm` ni `bridge`; driver Ethernet cargado.
- La exclusión de `r8169` bloquea `modprobe r8169`.

### ISO final (`78cf761`)

- `/ext`: `all-modules.sqfs` (6 MB), `firmware.sqfs` (15 MB), `root.sqfs`
  (110 MB), docker, glibc y opencode.
- `root.sqfs` ya no contiene `/lib/firmware` ni `/lib/modules` (mount directo
  verificado); `sbin/modprobe -> modprobe-ta`, `modprobe.kmod -> ../bin/kmod`.
- QEMU + KVM `-m 256M` modo server: `firmware.sqfs` montado como lowerdir,
  zram0 zstd, `LSDMOD_ABSENT` snd/bluetooth/drm/bridge, `LSDMOD_ETHERNET_OK`,
  `EXCLUSION_BLOCKED`, `SMOKE_DONE`.
