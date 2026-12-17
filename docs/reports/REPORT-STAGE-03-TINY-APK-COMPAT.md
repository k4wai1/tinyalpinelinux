<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-STAGE-03-TINY-APK-COMPAT

Validación real de `tiny-apk` (Etapa 3) en QEMU+KVM y revisión delta de R-1.

- Rama: `feat/stage-03-tiny-apk-99-compat`
- Binario validado: `tiny-apk` estático musl (`static-pie linked`); la ejecución
  final con todos los marcadores en verde usó `f4f1f88d…e604a`, y tras cerrar
  los NITs de la revisión delta se reconstruyó `22b7fd3e…42f9a`.
- Arranque: QEMU+KVM `-machine q35 -cpu host -smp 2 -m 512`, kernel de la ISO
  (`6.18.67-tinyalpine`), modo server, disco ext4 de staging/caché en `/dev/vda`.

## 1. Arnés de la prueba

La ISO del Sprint 8 no incluye `tiny-apk` ni claves apk en su rootfs, así que la
prueba inyecta una capa SquashFS superior (`harness.sqfs`, la última extensión
del cmdline = máximo lowerdir):

- `usr/sbin/tiny-apk`, `tiny-sys`, `tiny-persist` recién compilados (estáticos).
- `etc/apk/keys/*.rsa.pub` de Alpine (verificación real de firmas).
- `sbin/modprobe` y `usr/lib/kmod/modprobe` = `modprobe-ta` con
  `module-exclusions.conf` y la blacklist, para comprobar que `tiny-apk` no los
  sobrescribe.
- `/etc/tinyalpine/rc.init` del HEAD de la rama + hook `tinyapk-check.sh`
  activado con `tinyalpine.tinyapk=1`.

El disco ext4 adjunto contiene `/cache`, `/root` (root de instalación mínimo con
`etc/apk/world` y `repositories`) y la cápsula glibc + probe glibc real.

## 2. Resultado en la VM

Última ejecución: **18/18 marcadores OK** (`TINYAPK_E2E_OK`).

| Comprobación | Evidencia en el log serie |
|---|---|
| Binary correcto en el guest | `BIN_SHA: f4f1f88d…e604a` |
| Staging en RAM rechazado (b) | `STAGING_RAM_REJECTED` con el mensaje accionable |
| Índices + firmas | `UPDATE_OK` (`v3.22-main` 5647 paquetes, firma verificada) |
| Instalar | `ADD_OK`: 37 paquetes resueltos, 37 imágenes `.sqfs` |
| TLS real | `CURL_TLS_OK` (`curl -fsSI https://dl-cdn.alpinelinux.org/alpine/`) |
| Ejecutar | `jq-1.8.2`, `git version 2.49.1`, `htop 3.4.1`, `PY_OK {"ssl": true}` |
| R-1a: en uso | `htop en uso: 1 referencia(s) activas`; `MOUNT_KEPT_WHILE_USED` + `IMAGE_KEPT_WHILE_USED` |
| R-1b: desmontaje | `desmontado: …/htop`, `…lower`, `…lower-0..2`, `imagen eliminada`, `DEL_OK` |
| Post-del | `OVERLAY_UNMOUNTED_OK`, `CURL_AFTER_DEL_OK`, `JQ_AFTER_DEL_OK` |
| Rutas protegidas | hashes de `/sbin/modprobe`, `/usr/lib/kmod/modprobe` y `module-exclusions.conf` idénticos antes/después |
| glibc aislado | `GLIBC_EXIT=0`, `MUSL_LOADER_INTACT` (`/lib/ld-musl-x86_64.so.1` sin cambios) |
| RAM | arranque 477 MB totales (512 MB menos kernel/firmware), `add` de 37 paquetes: usado 28 → 49 MB, post-test 47 MB |
| Loops huérfanos | ninguno: tras R-1a/R-1b solo quedan los loops de las extensiones de la ISO |

## 3. Fallos reales encontrados y corregidos durante la validación

1. **Staging en RAM no detectado en arranque live** (commit `ccc8e6f`,
   `c650b57`): `/var/...` es overlay con `upperdir` tmpfs y `statfs` solo veía
   "overlay". Ahora se resuelve el `upperdir` de `/proc/mounts` (con desescapado
   `\040` y overlays anidados) y el error nombra `--stage`/`TINYAPK_STAGE_DIR` y
   `TINYAPK_ALLOW_VOLATILE_STAGING=1`.
2. **Symlink absoluto rechazado** (commit `f8ec480`): `ca-certificates` trae
   `etc/ssl1.1/cert.pem -> /etc/ssl/cert.pem`; al montarse en `/` no escapa.
   `parents_are_safe` sigue impidiendo escribir a través de un padre symlink y
   `is_protected_path` normaliza `/` inicial (un link a `/sbin/modprobe` se
   rechaza).
3. **`.apk` cacheado truncado reutilizado** (commit `3cf28ab`): un 0-byte de una
   descarga interrumpida daba `E/S: failed to fill whole buffer`. Ahora se
   compara con `S:` del índice y se re-descarga (offline distingue
   "falta" de "truncado").
4. **Libs del mountpoint invisibles al loader** (commit `a1c4b3d`): jq fallaba
   con `libjq.so.1 not found` aunque los lowerdirs estaban montados; musl solo
   busca `/lib` y `/usr/lib` del root real. `run` antepone ahora
   `<mount>/usr/lib:<mount>/lib` a `LD_LIBRARY_PATH`.
5. **`del` borraba imágenes compartidas** (commit `c650b57`): se niega a borrar
   una imagen loop-montada como lowerdir por otro paquete
   (`/sys/block/loop*/loop/backing_file`).

## 4. Comportamiento observado (sin defecto)
- En R-1a el montaje se conserva mientras hay un proceso activo (`--force` no
  desmonta paquetes en uso; la 1ª referencia la retiene el propio `ondemand`).
- Tras `del` de htop, `curl` https y `jq` siguen funcionando: las dependencias
  compartidas (`musl`, `libssl3`, etc.) no se borraron.

## 5. NITs de la revisión delta (DeepSeek, APPROVED-WITH-NITS) cerrados

- `loop_backing_mount` solo bloquea el borrado si hay un **montaje real** de la
  imagen (un loop attached sin montar ya no da falso positivo) y canonicaliza
  ambos lados (sin falso negativo con rutas symlink).
- `add` también protege las imágenes stale de una versión anterior que sigan
  loop-montadas por otro paquete.
- `is_protected_path` tolera barras repetidas (`//sbin/modprobe`).
- `unescape_mount_field` no puede panickar con UTF-8 multibyte ni corromper
  caracteres no ASCII.
- `rustfmt` aplicado a los ficheros tocados.

## 6. Deuda conocida (no bloqueante)

- `pkg@edge` se acepta y guarda en `world`, pero el resolvedor no interpreta
  `@tag`.
- En un arranque live sin disco extra el staging por defecto se rechaza (por
  política): hay que pasar `--stage DIR` / `TINYAPK_STAGE_DIR` a un disco real
  (o forzar `TINYAPK_ALLOW_VOLATILE_STAGING=1`).
- Los binarios del target `x86_64-alpine-linux-musl` requieren
  `RUSTFLAGS='-C target-feature=+crt-static'` para quedar estáticos (el
  `.cargo/config.toml` solo lo fija para `x86_64-unknown-linux-musl`).
- Los tests del target musl deben correr con el `target/` del worktree limpio de
  restos de ejecuciones antiguas (un artefacto de test obsoleto puede dar un
  falso FAILED).
