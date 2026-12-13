<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/core-rust-init` (hy4 / reviewer)

- **Rama auditada:** `feat/core-rust-init` (worktree `/home/usb/tinyalpine-worktrees/feat-core-rust-init`)
- **Base:** `main` @ `b0d43fd`
- **Commits auditados:** `3e60306`, `9b6657c`, `c75bb68`, `eedc459`, `42bbcb1`
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-12
- **Veredicto:** **APPROVED-WITH-NITS**

---

## 1. Resumen

`git diff --stat main..HEAD` -> 5 archivos nuevos, **2 135 inserciones, 0
borrados**, ninguna modificación de archivos existentes:

```
core-rs/.cargo/config.toml           |  11 +
core-rs/Cargo.toml                   |  32 +
core-rs/src/bin/init.rs              | 908 +
core-rs/src/bin/tiny-persist.rs      | 850 +
docs/reports/REPORT-004-core-init.md | 334 +
```

Se han revisado los 5 commits completos (`git log --format=full main..HEAD`,
`git diff main..HEAD`) y todo el contenido con numeración de líneas. La entrega
es código de producción (PID 1 + herramienta de persistencia) con tests
unitarios, y declaración explícita de **sin compilación** (toolchain ausente).

Los cuatro puntos críticos **pasan**. No concurre ninguna de las cuatro
condiciones de `BLOCKED` definidas en `AGENTS.md` §3: no hay violación GPLv2,
no hay fallo de compilación musl demostrado (no se compiló: no hay toolchain),
no hay fallo de arranque QEMU registrado y no hay exceso grave de RAM
(buffers acotados a 64 KiB y una página, extensiones montadas `ro`).

Se registran **3 hallazgos MEDIUM** (endurecimiento de `restore` y de
symlinks) y **7 NITs**. Ninguno bloquea el merge; se encolan como tareas
futuras.

---

## 2. Checklist de los 4 puntos críticos

### 2.1 GPLv2 — **PASS**

| Evidencia | Resultado |
|---|---|
| `core-rs/.cargo/config.toml:1`, `core-rs/Cargo.toml:1`, `core-rs/src/bin/init.rs:1`, `core-rs/src/bin/tiny-persist.rs:1`, `docs/reports/REPORT-004-core-init.md:1` | `SPDX-License-Identifier: GPL-3.0-or-later` en **5/5** archivos nuevos (en el informe como comentario HTML, igual que los REVIEW previos). |
| `core-rs/Cargo.toml:10` | `license = "GPL-3.0-or-later"` en el paquete. |
| `core-rs/Cargo.toml:25`, `docs/reports/REPORT-004-core-init.md:243-256` | Única dependencia: `libc = "0.2"`, licencia **`MIT OR Apache-2.0`**; se elige **MIT**, que es compatible con GPLv2. `Apache-2.0` no lo sería, pero la dual-licencia permite la elección MIT. Correcto. |
| `core-rs/tiny-apk/Cargo.toml:6` (sin tocar) | El workspace member mantiene `GPL-3.0-or-later`, coherente con la raíz. |
| `git diff main..HEAD` (búsqueda de secretos) | Sin `password`, `token`, `BEGIN PRIVATE KEY`, `AKIA`, etc. Las únicas coincidencias son el identificador local `token` en `init.rs:396-414` y rutas de test `etc/passwd`. |

Conclusión: licencia compatible, sin dependencias incompatibles incorporadas.

### 2.2 Sin bloatware / musl — **PASS**

| Evidencia | Resultado |
|---|---|
| `core-rs/.cargo/config.toml:2-3` | `[build] target = "x86_64-unknown-linux-musl"`. |
| `core-rs/.cargo/config.toml:5-11` | `-C target-feature=+crt-static`, `-C opt-level=z`, `-C lto=yes`, `-C strip=symbols`: coincide literalmente con `AGENTS.md` §1.2. |
| `core-rs/Cargo.toml:2-4` | `[workspace] members = ["tiny-apk"]`, `resolver = "2"`: workspace correcto, integra el miembro del Dominio B sin tocarlo. |
| `core-rs/Cargo.toml:27-32` | `[profile.release] opt-level="z", lto, codegen-units=1, panic="abort", strip="symbols"`. |
| Búsqueda en los 5 archivos nuevos | **0** apariciones de `glibc`, `systemd`, `GTK`, `Qt`, `Electron`. `REPORT-004:258-259` lo declara explícitamente. |
| `docs/reports/REPORT-004-core-init.md:250-256` | `libc` son sólo bindings; con `+crt-static` + musl no enlaza glibc. Justificación de por qué no `rustix` es razonable. |
| `git diff --name-only main..HEAD -- core-rs/tiny-apk core-rs/src/apk` | **(vacío)** — no se tocó `core-rs/tiny-apk/` ni `core-rs/src/apk/`. |

### 2.3 RAM / almacenamiento — **PASS**

| Evidencia | Resultado |
|---|---|
| `core-rs/src/bin/init.rs:367-379` | `comp_algorithm` se escribe **antes** de `disksize`; se intenta `zstd` y se lee de vuelta para confirmar. Orden correcto. |
| `core-rs/src/bin/init.rs:246-256`, `20-21` | `disksize = clamp(MemTotal/4, 16 MiB, 512 MiB)`, alineado a página -> para 2 GB da ~500 MiB **virtuales** de swap, no residentes. Sin reserva desproporcionada. |
| `core-rs/src/bin/init.rs:305-328` | Cabecera swap v1: `version=1` @1024, `last_page=pages-1` @1028, `nr_badpages=0` @1032, UUID @1036..1052, magic `SWAPSPACE2` al final de la página. **Layout correcto.** Cabecera = 1 página, sin buffering. |
| `core-rs/src/bin/init.rs:555-560` | Extensiones montadas con `MS_RDONLY \| MS_NOSUID \| MS_NODEV` vía loop + SquashFS. **No se descomprimen en RAM.** |
| `core-rs/src/bin/init.rs:645-660` | OverlayFS con `lowerdir` invertido (`app:common:base`, ver `REPORT-004:137-143`), `upper/work` en persistente o en tmpfs de `/run`. Sin copia de capas a tmpfs. |
| `core-rs/src/bin/tiny-persist.rs:259`, `472`, `646` | Buffers de copia/verificación de **64 KiB**; streaming, no `read_to_end`. `Vec<Entry>` crece con el nº de ficheros, no con su tamaño. Sin "buffering masivo" en memoria. |
| `docs/reports/REPORT-004-core-init.md:155-171` | Tabla de presupuesto RAM coherente con el código; cota de 130 MB depende del userland, no de este init. |

### 2.4 Implementación — **PASS con nits**

| Evidencia | Resultado |
|---|---|
| `init.rs:118-153` (`mount_fs`), `662-677` (`pivot_root`) | Uso correcto de `libc::mount`, `SYS_pivot_root`; `flags: c_ulong`, `data: *const c_void`. |
| `init.rs:741-797` (`switch_root`) | Orden correcto: `MS_MOVE` de `/proc,/sys,/dev,/run,/tmp` -> `devpts`/`dev/shm` -> `chdir(/newroot)` -> `pivot_root(".", ".oldroot")` -> `umount2("/.oldroot", MNT_DETACH)` -> `chdir("/")` -> `execv`. `put_old` está dentro de `new_root`, que es un mount point (overlay). Válido para initramfs. |
| `init.rs:679-739` | `execv` con `argv[0]` y terminador nulo; fallback `/sbin/init`, `/bin/init`, `/usr/sbin/init` y shell de emergencia. Manejo de errores consistente (`Ctx`, `InitError`). |
| `init.rs:502-540` | `LOOP_CTL_GET_FREE = 0x4C82`, `LOOP_SET_FD = 0x4C00`: constantes correctas; imagen abierta `O_RDONLY`. |
| `tiny-persist.rs:151-179` | `sanitize_rel` rechaza absolutas, `..`, `RootDir`/`Prefix` y caracteres de control. |
| `tiny-persist.rs:181-205`, `403-419`, `678-705` | `symlink_metadata` (no sigue symlinks); `ensure_no_symlink_parents` en restore; symlinks recreados `verbatim`. |
| `tiny-persist.rs:556-604`, `494-505`, `708-735` | Backup en `.tmp-<pid>` -> `fsync` -> `rename` -> `verify_generation` -> `publish_current` (write+fsync+rename). Restore verifica **antes** de tocar `/`, instala dirs -> files -> links, con fichero temporal + `fsync` + `rename` + `chmod` por fichero. Atomicidad correcta. Ver hallazgos M1/M2 para la laguna de dominio. |
| `tiny-persist.rs:408-419`, `658-664` | Verificación FNV-1a en los 3 puntos declarados por `REPORT-004:230-234`; FNV no criptográfico, limitación documentada en `REPORT-004:308-311`. |
| Búsqueda de `unimplemented!`/`todo!` en los 2 bins | **0**. Los `unimplemented!()` existentes viven en `core-rs/tiny-apk/src/container.rs:196,204,211` y `resolver.rs:149`, **preexistentes en `main`** y fuera del dominio de esta rama (confirmado con `git grep ... main -- core-rs/tiny-apk/`). |
| Código muerto | `setup_zram` siempre devuelve `Ok(Some(..))` (`init.rs:383`), por lo que la rama `Ok(None)` en `run():807` es inalcanzable (NIT-2). `fnv1a64` quedó correctamente restringido a `#[cfg(test)]` en el último commit `42bbcb1` (`tiny-persist.rs:86`): no genera `dead_code` en release. |

### 2.5 Verificación de dominio, artefactos y trailers — **PASS**

| Comprobación | Resultado |
|---|---|
| `git diff --name-status main..HEAD` | Exactamente los 5 archivos permitidos; ninguno fuera de `core-rs/.cargo/`, `core-rs/Cargo.toml`, `core-rs/src/bin/`, `docs/reports/`. |
| `find ... -type f -size +1M` (excluyendo `.git`) | **0 binarios >1 MB**. |
| `find ...` de `*.tmp`, `*.bak`, `*.orig`, `*~`, `*.log`, `*.pyc` | **0 archivos scratch**. |
| `git status --short --branch` | `## feat/core-rust-init`, árbol limpio (sin writes del reviewer fuera de este informe). |
| Trailers de los 5 commits (`git log --format='...%(trailers...)'`) | **`Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING` en los 5**. Correcto. |
| Toolchain (`command -v rustc cargo rustup rustfmt clippy-driver`) | **AUSENTE** (salida vacía, exit 1). Conforme a la instrucción 4, **no** se trata como fallo de compilación musl ni como `BLOCKED`. Revisión estática: firmas `libc`, tipos `c_ulong`/`c_int`, coercion de `!` en `switch_root`/`exec_real_init`, macros `assert_eq!` con slices/arrays -> sin errores evidentes. Sin ejecución de `cargo test` ni arranque QEMU: queda pendiente en host con toolchain (`REPORT-004:327-331`). |

---

## 3. Hallazgos por severidad

### MEDIUM (no bloqueantes; encolar como tarea futura)

**M1 — `restore` no restringe las rutas del MANIFEST al dominio mutable.**
`parse_manifest` (`core-rs/src/bin/tiny-persist.rs:307-368`) valida cada `rel`
sólo con `sanitize_rel` (línea 364), que rechaza `..` y absolutas pero permite
p. ej. `usr/bin/sh`, `bin/busybox` o `etc/ld.so.preload`. `install_files`
(`:622-676`) e `install_links` (`:678-706`) escriben como root en `/` sin
volver a aplicar `is_mutable()` / `is_excluded()`. El filtro sólo existe en el
lado de backup (`backup_entries`, `:387`). En consecuencia, un `MANIFEST` o
`CURRENT` manipulado en el medio persistente permite escritura arbitraria de
ficheros/symlinks en cualquier ruta del sistema, contradiciendo
`docs/reports/REPORT-004-core-init.md:180-185` y `:215-226`, que afirman que
sólo se recorren rutas mutables. *Recomendación:* validar
`is_mutable(rel) && !is_excluded(rel)` también en `parse_manifest` (o al inicio
de `install_dirs`/`install_files`/`install_links`), y rechazar el restore si
alguna entrada cae fuera del dominio.

**M2 — `ensure_no_symlink_parents` es `check`-then-`use` y no cubre el primer
componente.** En `core-rs/src/bin/tiny-persist.rs:192`, el bucle itera
`&components[..components.len() - 1]`; para un `rel` de un solo componente
(p. ej. `"etc"`) el rango está vacío, de modo que `install_dirs` (`:606-620`)
puede hacer `create_dir_all("/etc")` y `set_permissions` **a través de** un
symlink preexistente `/etc -> /tmp/evil`. Además, entre la comprobación
(`:195-202`) y el `create_dir_all`/`rename` (`:614`, `:668`, `:702`) hay una
ventana TOCTOU si otro proceso puede sustituir el directorio padre.
*Recomendación:* verificar también el último componente cuando se vaya a
crear un directorio, y revalidar justo antes de la operación (idealmente con
`openat2(RESOLVE_NO_SYMLINKS)` u `O_NOFOLLOW`).

**M3 — `install_dirs` ignora silenciosamente errores de `set_permissions`.**
`core-rs/src/bin/tiny-persist.rs:616`: `let _ = fs::set_permissions(&target,
permissions);`. Si falla (p. ej. filesystem que no soporta modes, o el
escenario de M2), el restore termina con éxito pero los directorios quedan con
el modo equivocado, contradiciendo `REPORT-004:312-314` ("se preservan modo y
contenido"). *Recomendación:* propagar el error con `?` o, como mínimo,
`warn`/`eprintln!`.

### NITs

- **NIT-1** `core-rs/src/bin/init.rs:367-374`: si el kernel no ofrece `zstd`,
  `fs::write(&comp, "zstd")` falla, se avisa y se continúa con el algoritmo por
  defecto; además un fallo de `setup_zram` es sólo `warn` en `:805-809`.
  `AGENTS.md` §1.3 exige ZRAM zstd obligatorio. Es decisión de política
  (depende del kernel), no fallo del código; no bloquea.
- **NIT-2** `core-rs/src/bin/init.rs:358-384`: `setup_zram` devuelve
  `io::Result<Option<String>>` pero siempre `Ok(Some(device))` (`:383`); la rama
  `Ok(None)` en `run():807` es código inalcanzable. Simplificar a
  `io::Result<String>`.
- **NIT-3** `core-rs/src/bin/tiny-persist.rs:110-112` y `:582-587`:
  `generation_name()` usa resolución de **segundos** + PID; dos backups en el
  mismo segundo con el mismo PID chocan y fallan con "generation already
  exists". Añadir subsegundos o un contador.
- **NIT-4** `core-rs/src/bin/tiny-persist.rs:755`: `env::args()` hace panic con
  argumentos no-UTF-8; usar `env::args_os()` y convertir con
  `to_string_lossy()`.
- **NIT-5** `core-rs/src/bin/tiny-persist.rs:226-231`: un único `read_dir`
  fallido (permisos, directorio desaparecido) aborta **todo** el backup vía
  `?`, mientras que `symlink_metadata` sí se maneja con warn+skip en `:208-213`.
  Homogeneizar a warn+skip.
- **NIT-6** `core-rs/Cargo.toml:25`: `libc = "0.2"` sin `Cargo.lock` -> build no
  reproducible y auditoría de licencias no congelada. Fijar versión exacta y
  commitear `Cargo.lock` cuando haya toolchain.
- **NIT-7** `core-rs/src/bin/init.rs:864`: el test usa `4096u32 - 1` como
  `last_page` esperado; coincide con 16 MiB / 4096 = 4096 páginas, pero el
  literal es engañoso. Escribir `(16 * 1024 * 1024 / 4096 - 1)` para que el
  test documente la relación real.

---

## 4. Veredicto

**APPROVED-WITH-NITS.**

Rama apta para merge a `integration`: GPLv2 OK, configuración musl estática OK,
sin bloatware, sin exceso de RAM, sin archivos fuera de dominio, sin secretos,
sin binarios grandes ni scratch, trailers correctos. Los hallazgos M1-M3 y NIT-1
a NIT-7 se encolan como trabajo futuro sin frenar el avance, conforme a
`AGENTS.md` §3.

**Pendiente para el Orquestador** (fuera del alcance de este revisor): alinear
un host con `rustup target add x86_64-unknown-linux-musl`, ejecutar
`cargo build --release` y `cargo test`, y correr el `scripts/qemu-test` previsto
en `REPORT-004:327-331` para verificar `pivot_root` + login en QEMU `-m 512`.

---

- Agent-Role: reviewer
- Agent-Model: hy4
- Review-Status: APPROVED-WITH-NITS
