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

Verificado en QEMU+KVM (ISO del CI `50049091611`): `modprobe -v
mac80211_hwsim` → `rc=0`, cargando en orden `libarc4`, `cfg80211`,
`mac80211` y `mac80211_hwsim` (todos `.ko.zst`); con `mac80211_hwsim` en
`/etc/tinyalpine/module-exclusions.conf` el wrapper lo rechaza (`rc=1`, 0
módulos cargados).

## 2. RAM del perfil Server

- `udevd` (≈2.8 MB RSS) solo se arranca en perfil `desktop`
  (`tinyalpine.desktop=1`). El perfil `server` usa devtmpfs + coldplug por
  modalias, suficiente para red, almacenamiento y SSH.
- `tiny-net detect` ya no etiqueta como Ethernet los enlaces virtuales
  (`hwsim0`, `sit0`): `classify_interface` devuelve `Other` si no hay
  `device` ni `wireless`. `mac80211_hwsim` se sigue mostrando como Wi-Fi de
  prueba.

Medición en QEMU+KVM (`-m 256M`, ISO del CI, red + SSH arriba). `free -m`
quedó guardado en el log serie (`Mem: 227 total, 31 used` para el escenario
base). El desglose `MemAvailable`/`Slab`/`AnonPages` se midió por SSH en esa
misma sesión, pero no se guardó en fichero: son cifras de una sola ejecución
que deben volver a medirse para tener evidencia reproducible.

| Escenario | `free -m` usado (serial log) | MemAvailable | Slab | AnonPages |
|---|---|---|---|---|
| a) Server + Ethernet + SSH | **31 MB** | (no guardado) | (no guardado) | (no guardado) |
| b) + `mac80211_hwsim` | **32 MB** | (no guardado) | (no guardado) | (no guardado) |

La radio Wi-Fi añade ~1 MB. La mayor parte del uso es kernel + Slab, no
procesos. Queda en el límite: no hay holgura, aunque sí se cumple < 32 MB en
el escenario base según `free -m`.

## 3. Otros NITs

- `wifi connect` ya espera asociación (`wpa_state=COMPLETED`, con timeout)
  antes de `udhcpc` (`tiny-net.rs`, `wait_for_association`).
- `assemble-guest-root.sh` verifica también `/usr/bin/dropbearkey`
  (fail-fast si falta).
- Split de firmware: `build-unified-iso.sh` lo aplica también con
  `--root-dir` (extrae `lib/firmware` del árbol y construye `firmware.sqfs`).

## Validación

- `bash -n`/`sh -n` de los scripts tocados.
- `cargo test --manifest-path core-rs/Cargo.toml`: 169 passed (17 init,
  78 tiny-apk, 40 tiny-net, 21 tiny-persist, 13 tiny-sys).
- CI `50049091611` verde (kernel, MangoWC, rust, ISO).
- QEMU+KVM `-m 256M`: SSH por clave pública, DHCP, modprobe con
  dependencias, exclusión y las mediciones de RAM de arriba.
