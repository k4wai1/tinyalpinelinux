# REPORT-STAGE-02.5-FIXES

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

- Rama: `feat/stage-02.5-pre-stage3` (desde `14cc98f`)
- Fecha: 2026-12-17

## 1. `modprobe` con `.ko.zst` (causa raíz)

Síntoma: `modprobe mac80211_hwsim` devolvía `rc=1` sin mensaje, mientras
`insmod` con la misma ruta `.ko.zst` funcionaba.

No era falta de soporte zstd: `kmod --version` muestra `+ZSTD +XZ +ZLIB
+OPENSSL`. La causa real es que **kmod elige el subcomando por `argv[0]`**:
`/sbin/modprobe.kmod -> ../bin/kmod` no es un nombre reconocido, así que kmod
imprime su ayuda y sale con 1 sin cargar nada.

Arreglo (sin recomprimir módulos ni recompilar kmod):

- `assemble-guest-root.sh` instala symlinks con nombres correctos:
  `/usr/lib/kmod/modprobe -> /bin/kmod` y `/usr/lib/kmod/modinfo -> /bin/kmod`.
- `modprobe-ta` delega en `/usr/lib/kmod/modprobe` (no en `modprobe.kmod`).
- `all-modules.sqfs` mantiene los `.ko.zst` (SquashFS ya va comprimido con
  zstd; kmod los descomprime en vuelo).

Verificación en QEMU+KVM (pendiente en este informe hasta la prueba final):
`modprobe` vía `modprobe-ta` carga `mac80211_hwsim` con sus dependencias
(`mac80211`, `cfg80211`, `libarc4`) y la exclusión en
`/etc/tinyalpine/module-exclusions.conf` lo bloquea.

## 2. RAM del perfil Server

- `udevd` (≈2.8 MB RSS) solo se arranca en perfil `desktop`
  (`tinyalpine.desktop=1`). El perfil `server` usa devtmpfs + coldplug por
  modalias, suficiente para red, almacenamiento y SSH.
- `tiny-net detect` ya no etiqueta como Ethernet los enlaces virtuales
  (`hwsim0`, `sit0`): `classify_interface` devuelve `Other` si no hay
  `device` ni `wireless`. `mac80211_hwsim` se sigue mostrando como Wi-Fi de
  prueba.
- Medición (QEMU+KVM `-m 256M`, pendiente de la prueba final): `free -m`,
  `MemAvailable`, `Slab`, `AnonPages` en (a) Ethernet+SSH y (b) con
  `mac80211_hwsim`.

## 3. Otros NITs

- `wifi connect` ya espera asociación (`wpa_state=COMPLETED`, con timeout)
  antes de `udhcpc` (`tiny-net.rs`, `wait_for_association`).
- `assemble-guest-root.sh` verifica también `/usr/bin/dropbearkey`
  (fail-fast si falta).
- Split de firmware: `build-unified-iso.sh` lo aplica también con
  `--root-dir` (extrae `lib/firmware` del árbol y construye `firmware.sqfs`).

## Validación

- `bash -n`/`sh -n` de los scripts tocados.
- `cargo test --manifest-path core-rs/Cargo.toml` (resultado en el commit).
- QEMU+KVM `-m 256M`: modprobe con dependencias, exclusión, RAM en dos
  escenarios y SSH.
