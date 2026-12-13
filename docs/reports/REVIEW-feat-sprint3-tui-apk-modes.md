<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint3-tui-apk-modes`

- **Rama:** `feat/sprint3-tui-apk-modes` (base `main` @ `e832c3b`)
- **Commits auditados:** `5377ad8`, `5e6dc56`, `6bb5d36`, `f4617a4`
- **Rol:** revisor (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-13
- **Toolchain de verificación:** rustc 1.85.0 (`x86_64-unknown-linux-musl`),
  `CARGO_HOME=/home/usb/.cache/tinyalpine-rust/cargo`, `CARGO_BUILD_JOBS=1`,
  `CARGO_TARGET_DIR=/home/usb/.cache/tinyalpine-rust/target-review`
  (directorio propio del revisor; no se tocaron artefactos del builder).

## Veredicto

**APPROVED-WITH-NITS.** No concurre ninguna de las cuatro causas de `BLOCKED`:
licencia GPL-3.0-or-later correcta, compilación musl limpia (tests y `--release`
reejecutados por este revisor), sin cambios en `kernel/` ni en `init.rs` (por lo
que no se introduce riesgo de arranque QEMU) y presupuesto de RAM controlado
(buffers acotados de 64 KiB, sin descompresión de `.apk` en tmpfs). Los hallazgos
son mejoras funcionales/endurecimiento, uno de ellos declarado explícitamente
como limitación en REPORT-009; no frenan el merge.

## 1. Checklist con evidencia

| # | Comprobación | Evidencia | Resultado |
|---|--------------|-----------|-----------|
| 1 | SPDX GPL-3.0-or-later en archivos nuevos | `core-rs/src/apk/modes.rs:1`, `core-rs/src/apk/search.rs:1`, `core-rs/src/bin/tiny-net.rs:1`, `core-rs/src/bin/tiny-sys.rs:1`, `core-rs/src/bin/tiny-apk.rs:1`, `core-rs/src/bin/tiny-persist.rs:1`, `core-rs/Cargo.toml:1`, `core-rs/.gitignore:1`, `docs/reports/REPORT-009-tui-and-ephemeral-apk.md:1` | OK |
| 2 | Sin dependencias incompatibles / bloatware | `core-rs/Cargo.toml:36-41` (`libc`, `flate2` rust_backend, `sha1`, `sha2`, `rsa`); sin GTK/Qt/glibc/systemd; TUI por líneas (`tiny-net.rs:321-329`, `tiny-sys.rs:302-310`, `tiny-persist.rs:1247-1255`) | OK |
| 3 | Ámbito de rutas | `git diff --name-only main..HEAD` → solo `core-rs/*` y `docs/reports/REPORT-009-…md` | OK |
| 4 | Cierre NIT M-1 (`etc/ld.so.preload`) | `tiny-persist.rs:33-42` (denylist), `:223-225` (`should_persist`), `:340-353` (`validate_mutable_rel`), `:597-657` + `:654` (`parse_manifest` valida cada entrada), `:1209-1215` (`add_path`), test `:1520-1530` | OK |
| 5 | Cuatro modos de ciclo de vida | `apk/modes.rs:28-88` (`LifecycleMode`, `parse`, `allows_network`), `:96-212` (`ModeTable`), `:214-263` (`MountRefs`), `:310-407` (`SessionOutcome`/`MountOps`/`EphemeralSession`); CLI en `tiny-apk.rs:64-79`, `:472-478`, `:608-656` | OK (con NIT-1) |
| 6 | `offline` fail-closed, sin fallback a red | `tiny-apk.rs:117-119` (update rechazado), `:240-248` (sin descarga si falta `.apk`), `:328-340` (índice local obligatorio), `:819-831` (firma fail-closed), `:472-478` (`cmd_offline` fuerza `--offline`) | OK |
| 7 | Sin regresión APK (streaming, OR `a,b`, `><`, firma) | `git diff` confirma que `resolver.rs`, `index.rs`, `container.rs`, `version.rs`, `layer.rs`, `mutable.rs` NO se modifican; solo declarations en `apk/mod.rs:25-32`. Los 66 tests de `tiny-apk` (incl. resolver OR/`><`, versión, firma) pasan | OK |
| 8 | TUI + subcomandos CLI equivalentes | `tiny-apk.rs:64-79` + `:658-740`; `tiny-persist.rs:1118-1207` + `:1368-1432`; `tiny-net.rs:377-401` + `:331-375`; `tiny-sys.rs:357-392` + `:312-355` | OK |
| 9 | tiny-persist: rutas y allowlist | `tiny-persist.rs:197-216` (`normalize_rel_path`), `:303-331` (`sanitize_rel` rechaza `..`, absoluta, controles), `:364-409` (`open_parent_dir` con `O_NOFOLLOW` desde `/` en cada componente), `:930-1020` (restore atómico vía `openat`/`renameat`) | OK (con NIT-3) |
| 10 | tiny-persist: autocompletado + tamaño previo | `tiny-persist.rs:1269-1330` (`complete_paths` numerado), `:1382-1390` y `:1415-1425` (previsualización antes de guardar) | OK |
| 11 | tiny-net: parser `iw`, `--dry-run`, sin stack pesado | `tiny-net.rs:157-214` (parser `BSS`/`SSID`/`signal`/`freq`/`RSN`/`WPA`), `:97-109` (validación de interfaz), `:216-229` (dry-run) | OK (con NIT-2) |
| 12 | tiny-sys: persiste antes de apagar, aborta si falla, exige confirmación | `tiny-sys.rs:260-283` (`cmd_power`: `run_argv(persist,false)?`, aborta si `status != 0`, luego energía), `:132-134` (`should_execute = !dry_run && yes`), `:268-274` (sin `--yes` → error), test `:443-452`; `--dry-run` en `:263-267` y `:219-223` | OK |
| 13 | RAM / almacenamiento | `tiny-persist.rs:549`, `:762`, `:967` (buffers de 64 KiB, streaming); `tiny-apk.rs:195` (`ensure_disk_staging`: staging en disco, no extracción en `/`); sin crates de UI | OK |
| 14 | Higiene (binarios/artefactos/secretos) | `git ls-tree -rl HEAD` sin blobs >1 MB; `core-rs/.gitignore:1-5` ignora `/target`, `*.rs.bk`, `*.sqfs`, `*.apk`; escaneo de secretos en archivos nuevos: 0 coincidencias | OK |
| 15 | Trailers de commits | `git log --format=full main..HEAD`: los 4 commits llevan `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING` | OK |

## 2. Reejecución real (números del revisor)

`cargo test --target x86_64-unknown-linux-musl` (jobs=1, `RUSTFLAGS=-C target-feature=+crt-static`):

| Binario | Tests | Resultado |
|---|---:|---|
| `init` | 8 | 8 passed, 0 failed |
| `tiny-apk` | 66 | 66 passed, 0 failed |
| `tiny-net` | 6 | 6 passed, 0 failed |
| `tiny-persist` | 14 | 14 passed, 0 failed |
| `tiny-sys` | 5 | 5 passed, 0 failed |
| **Total** | **99** | **99 passed, 0 failed** |

`cargo build --release --target x86_64-unknown-linux-musl --bins` (perfil `release`
de `.cargo/config.toml`, LTO, jobs=1; 11m27s):

| Binario | Bytes | `file` | `readelf -d` NEEDED |
|---|---:|---|---:|
| `init` | 461,040 | ELF 64-bit LSB pie, static-pie linked, stripped | 0 |
| `tiny-apk` | 878,808 | ELF 64-bit LSB pie, static-pie linked, stripped | 0 |
| `tiny-persist` | 530,640 | ELF 64-bit LSB pie, static-pie linked, stripped | 0 |
| `tiny-net` | 526,552 | ELF 64-bit LSB pie, static-pie linked, stripped | 0 |
| `tiny-sys` | 510,168 | ELF 64-bit LSB pie, static-pie linked, stripped | 0 |

Los cinco tamaños coinciden byte a byte con REPORT-009 §8.3; `tiny-net` y
`tiny-sys` quedan muy por debajo del límite de 2 MB. REPORTE-009 §8.2 (99 tests)
y §8.3 (tamaños/NEEDED) son **veraces**.

## 3. Hallazgos por severidad

### MEDIA — NIT-1: el contador de referencias es local al proceso; no coordina usuarios concurrentes

`MountRefs`/`EphemeralSession` son estructuras de datos en memoria
(`apk/modes.rs:214-263`, `:333-336`) y `cmd_lifecycle` crea una sesión **nueva en
cada invocación** (`tiny-apk.rs:643`). En uso real del CLI:

- Dos procesos `tiny-apk ephemeral PKG -- CMD` solapados cada uno ve
  `first = true` (`modes.rs:362`) e intenta `mount` (`modes.rs:364`); el segundo
  `mount` sobre un punto ya montado falla, o, si el primero termina antes,
  `release` llega a 0 y ejecuta `umount` (`modes.rs:380-390`) **mientras el otro
  usuario sigue ejecutando** desde ese montaje. Es decir: *sí se puede desmontar
  con usuarios activos* entre procesos.
- En `ondemand`/`onboot`, `run` adquiere la referencia y no la libera
  (`modes.rs:370-378`), pero la sesión se descarta al terminar `cmd_lifecycle`:
  la referencia se pierde y la siguiente invocación vuelve a intentar `mount`.
  No hay fuga de memoria, pero sí pérdida de la semántica de "una sola montura,
  N usuarios" entre ejecuciones.
- No hay hilos ni `Mutex`, luego no hay condiciones de carrera *intra*-proceso;
  la carrera es de tipo TOCTOU *entre* procesos sobre el punto de montaje.

Es una limitación **declarada** en `REPORT-009:303-310`, por lo que no bloquea;
pero conviene encolar un demonio/persistencia del refcount (o `flock` sobre el
mountpoint) para que el conteo sea real entre usuarios. Corrección sugerida:
archivo de estado con candado por clave, o `EphemeralSession` compartido vía
socket, antes de declarar `ephemeral` listo para producción concurrente.

### BAJA — NIT-2: `tiny-net` no escapa saltos de línea y escribe el PSK con permisos por defecto

`escape_wpa` (`tiny-net.rs:138-140`) escapa solo `\` y `"`. `cmd_connect`
(`:275-279`) únicamente rechaza SSID vacío, no caracteres de control; un SSID con
`\n` produce líneas extra en la configuración de `wpa_supplicant`
(`:142-155`), permitiendo inyectar directivas arbitrarias. Además `fs::write`
(`:286-287`) crea `/run/tiny-net/<if>.conf` con el modo por defecto (típicamente
0644), exponiendo el PSK a otros usuarios locales en tmpfs. Sugerencia: rechazar
control chars en SSID/PSK y crear el fichero con `OpenOptions`+`mode(0o600)`.

### BAJA — NIT-3: `install_links` no valida el destino del symlink

En `tiny-persist.rs:1022-1059` el *target* del enlace se acepta como cadena
arbitraria (absoluta o con `..`). El riesgo está mitigado porque toda escritura
posterior usa `open_parent_dir` con `O_NOFOLLOW` en cada componente
(`:364-409`), de modo que no se puede escribir *a través* de un enlace
symlinked; aun así, endurecer validando el target reduciría superficie ante un
`MANIFEST` manipulado.

### INFORMATIVO — NIT-4: verificaciones no ejecutadas en este host

Sin hardware Wi-Fi, sin montajes SquashFS reales y sin arranque QEMU; el refcount
se prueba con `MountOps` falso y la energía/Wi-Fi con `--dry-run`
(`REPORT-009:298-322`). Declarado honestamente; NITs, no bloqueo. Ningún cambio
de este branch toca `kernel/` ni `init.rs`, así que no se introduce regresión de
arranque.

### INFORMATIVO — NIT-5: guardado atómico sin `fsync` de directorio

`ModeTable::save` (`apk/modes.rs:189-200`) y `PersistConfig::save`
(`tiny-persist.rs:167-186`) usan `tmp`+`rename` sin `fsync` del directorio;
declarado en `REPORT-009:317-319`. Aceptable para el caso de uso.

## 4. Conclusión

Rama apta para fusión en `integration`. Los hallazgos se encolan como tareas
futuras sin frenar el avance; se recomienda priorizar NIT-1 antes de anunciar
`ephemeral` como multiusuario y NIT-2 antes del primer despliegue con Wi-Fi.
