<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-006 — Endurecimiento de seguridad/memoria (NITs de hy4) y build

- **Rama:** `feat/sprint2-hardening`
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-sprint2-hardening`
- **Base:** `main` @ `f0c42a4` (`merge(integration): Sprint 1`)
- **Dominio:** A (`kernel/`) + B/C (`core-rs/`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Estado:** hallazgos de seguridad y memoria cerrados. Tests reales ejecutados en
  contenedor `alpine:3.22` (host sin toolchain Rust). Ver §6.

---

## 1. Resumen ejecutivo

Se cierran los hallazgos de seguridad y de memoria que hy4 levantó en las
revisiones de Sprint 1 (`REVIEW-feat-core-rust-init.md`,
`REVIEW-feat-tiny-apk.md`, `REVIEW-feat-kernel-builder.md`). No se aborda el
bloatware ni se reescriben módulos completos: cada cambio es local y verificable.

| Origen | ID | Hallazgo | Fix | Archivo |
|---|---|---|---|---|
| core-init | M1 | `restore` no restringe el MANIFEST al dominio mutable → escritura arbitraria como root | allowlist `is_mutable && !is_excluded` en `parse_manifest` | `core-rs/src/bin/tiny-persist.rs:410,490` |
| core-init | M2 | `ensure_no_symlink_parents` es check-then-use y omite el primer componente | traversal con `openat(O_NOFOLLOW\|O_DIRECTORY)` + `*at` | `core-rs/src/bin/tiny-persist.rs:214-304,709-868` |
| core-init | M3 | `install_dirs` ignora errores de `set_permissions` | `fchmod` con error explícito | `core-rs/src/bin/tiny-persist.rs:731-737,802-808` |
| tiny-apk | M1 | `update`/`index --verify`/`add` no fallan con firma ausente/clave missing | `enforce_signature` fail-closed, override `--allow-unsigned` | `core-rs/src/bin/tiny-apk.rs:379-391` |
| tiny-apk | M2 | `repo_tag` pierde la serie → `edge/main` pasa como estable | conservar serie `v3.25-main`/`edge-main` | `core-rs/src/bin/tiny-apk.rs:395-425` |
| tiny-apk | M3 | `ApkContainer::open` hace `fs::read` del `.apk` completo | splitter gzip streaming sobre `File`; datos sólo SHA-256 en chunks | `core-rs/src/apk/container.rs:280-430,943-1005` |
| tiny-apk | M4 | `key_name` del `.SIGN.RSA.*` se une sin validar (`..`, separadores) | `validate_key_name` (basename estricto) | `core-rs/src/apk/container.rs:1032-1045` |
| tiny-apk | M5 | Parser sin grupos OR (`a,b`) ni `><` | `Dependency.or` + `DepOp::Checksum` | `core-rs/src/apk/index.rs:207-380`; `resolver.rs:512-540` |
| kernel | NIT-R2 | Varios descompresores SquashFS habilitados | sólo `CONFIG_SQUASHFS_ZSTD=y` + asserts | `kernel/configs/tinyalpine.config`; `kernel/build.sh:190-200` |
| kernel | NIT-R3 | `make-usb.sh` no valida ISO híbrida | El Torito + EFI (0xEF o GPT `EFI PART`) | `kernel/make-usb.sh:71-120,150-157` |
| kernel | NIT-R5 | `modules.dep` no generado | `depmod -b` + verificación; aborto explícito salvo override | `kernel/build.sh:405-420` |
| build | NIT-6 | `libc`/borrow rompen la compilación con toolchain actual | casts `ioctl as _`; `body` materializado antes del struct | `core-rs/src/bin/init.rs:506,535`; `core-rs/src/apk/version.rs:129-133` |

---

## 2. Entorno de verificación

- El host **no tiene** `rustc`/`cargo` ni target musl (`NO_HOST_RUST`). Por
  instrucción no se instalan paquetes en el host ni se usa `sudo`.
- Rust se ejecuta en el contenedor local `alpine:3.22` (ya presente), instalando
  `rust cargo musl-dev` dentro del contenedor.
- El `rust` de Alpine es nativo `x86_64-alpine-linux-musl`; no incluye el triple
  `x86_64-unknown-linux-musl` que fija `core-rs/.cargo/config.toml`. Los tests se
  lanzan con `--target x86_64-alpine-linux-musl`, que además evita el conflicto
  `-C lto=yes` del perfil de build con `embed-bitcode=no` del perfil de test
  (los `rustflags` del config son por-triple, así que no aplican a este target).
- Todo contenedor de prueba se elimina al terminar (`--rm`); no se dejan
  contenedores ni artefactos versionados.

Comandos de humo ejecutados en el host (sin Rust):

```sh
for f in kernel/*.sh; do bash -n "$f"; done          # todos OK
python3 -m py_compile kernel/extract-iso.py           # OK
```

---

## 3. `tiny-persist` — endurecimiento del restore (M1/M2/M3)

### 3.1 M1 — allowlist del MANIFEST

`parse_manifest` (`tiny-persist.rs:410`) valida ahora **cada** entrada:

- Rechaza registros desconocidos, número de campos incorrecto y modos octales
  inválidos (antes toleraba líneas malformadas).
- Llama a `validate_mutable_rel(&entry.rel)` (`:189`), que exige
  `is_mutable(rel) && !is_excluded(rel)`, rechaza rutas absolutas, `..`,
  componentes vacíos y caracteres de control.
- Un `MANIFEST`/`CURRENT` manipulado que intente `usr/bin/sh`, `bin/busybox` o
  `etc/ld.so.preload` se rechaza antes de tocar `/`.

`validate_mutable_rel` se usa además en `backup_entries` (`:490`) para que el
mismo criterio rija backup y restore.

### 3.2 M2 — fin de la ventana check-then-use

El restore ya no compone rutas y las escribe: recorre el árbol con descriptores:

- `ensure_no_symlink_parents` (`:214`) abre `/` y desciende cada componente con
  `openat(..., O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC)`, incluyendo el primer
  componente (`etc`), cerrando el hueco de `/etc -> /tmp/evil`.
- `install_dirs` usa `mkdirat` + `openat_dir` + `fchmod` (`:709-740`).
- `install_files` escribe a un temporal vía `openat(O_NOFOLLOW|O_CREAT|O_EXCL)`,
  hace `fsync`, `fchmod` y `renameat` (`:743-833`).
- `install_links` usa `symlinkat`/`unlinkat` relativos al descriptor padre
  (`:835-868`).
- Ante cualquier componente que sea symlink se devuelve error, no se sigue.

### 3.3 M3 — propagación de errores de permisos

`fchmod` sobre directorios (`:731`) y ficheros (`:802`) devuelve error con el
modo y la ruta; el restore ya no termina en verde con modos incorrectos.

### 3.4 Tests

Se añadieron/actualizaron tests unitarios: `sanitize_rejects_traversal`,
`manifest_rejects_paths_outside_mutable_domain`, `manifest_rejects_unknown_record`,
`mutable_and_excluded_prefixes`, `generation_names_are_validated`,
`manifest_roundtrip`, `fnv_vectors`. Resultado real: **7 passed** (§6).

---

## 4. `tiny-apk` — seguridad, memoria y fidelidad (M1–M5)

### 4.1 M3 — `.apk` en streaming (memoria)

`ApkContainer::open` (`container.rs:943`) ya **no** hace `fs::read(path)`.
Ahora:

- `read_gzip_member_stream` (`:280`) lee un miembro gzip desde un `File` con
  buffers de 64 KiB y valida CRC32/ISIZE.
- Sólo firma y control se materializan, con tope `MAX_METADATA_BYTES = 16 MiB`
  (`:92,338`).
- El miembro de datos nunca se descomprime en `open`: se guarda su rango y se
  calcula su SHA-256 en chunks con `sha256_file_range` (`:425`) /
  `hash_file_range` (`:396`), buffer de 64 KiB.
- La extracción sigue siendo a fichero temporal en disco (`extract_data_to_staging`),
  no a RAM.

Pico estimado en `open`: **≈16.3 MiB** (16 MiB de metadatos + 2×64 KiB de
descompresión + 64 KiB de hash), independiente del tamaño del `.apk`. Antes era
igual al tamaño comprimido completo (decenas/cientos de MB).

### 4.2 M4 — `key_name` sin traversal

`validate_key_name` (`container.rs:1032`) exige un basename: rechaza vacío, `.`,
`..`, `/`, `\` y caracteres de control. `verify_signature` lo aplica antes de
`keys_dir.join(...)`, de modo que un `.SIGN.RSA...` malicioso no puede leer una
clave fuera de `/etc/apk/keys`.

### 4.3 M1 — firmas fail-closed

`enforce_signature` (`tiny-apk.rs:379`) convierte `Missing`/`KeyMissing` en error
salvo `--allow-unsigned`. Se aplica en:

- `cmd_update` (`:101`): firma por repositorio.
- `cmd_index --verify` (`:125`): índice local.
- `cmd_add`/`upgrade` (`:174`): índice cacheado, **reverificado** antes de usarlo.

### 4.4 M2 — estabilidad por serie

`repo_tag` (`tiny-apk.rs:408`) conserva el segmento de serie anterior al canal:
`.../v3.25/main` → `v3.25-main`, `.../edge/main` → `edge-main`. Así el filtro
`StableOnly` de `resolver.rs` ve la serie y no acepta `edge` como estable.

### 4.5 M5 — grupos OR y `><`

- `Dependency::parse` (`index.rs:288`) divide por `,` y guarda alternativas en
  `or: Vec<Dependency>`; `alternatives()` (`:363`) itera primaria + OR.
- `DepOp::Checksum` (`:216,228`) modela `name><Q1...` con
  `Dependency.checksum: Option<String>`.
- `resolver::matches_any` (`:512`) es OR-aware; `matches_single` (`:517`) compara
  el checksum `C:` codificado (`pkg.checksum.encode()`) para `><`, y
  `provide_matches` (`:534`) no trata un checksum como versión.

### 4.6 Tests

Tests añadidos en `index.rs` (parseo OR: `dep.alternatives().count() == 2`,
checksum), `resolver.rs` (matcher OR/checksum, helper
`repo_allowed_for_test`) y `tiny-apk.rs` (`repo_tag_keeps_release_series`, firma
fail-closed). Resultado en §6.

### 4.7 Fixes de build con la toolchain actual (NIT-6)

`libc` no está fijado con `Cargo.lock`, y las versiones actuales exponen dos
errores de compilación preexistentes que impedían `cargo test`:

1. `libc 0.2.191` cambió la firma de `libc::ioctl` para que el request sea
   `Ioctl` (`i32` en musl) en vez del `c_ulong` histórico. `init.rs:506` y
   `:535` pasaban constantes `libc::c_ulong` y fallaban con
   `expected i32, found u64`. Se corrige con casts inferidos
   `LOOP_CTL_GET_FREE as _` (`:506`) y `LOOP_SET_FD as _` (`:535`), portables
   entre versiones de `libc`.
2. `AlpineVersion::parse` (`core-rs/src/apk/version.rs:132`) movía `raw` al
   struct mientras `body` aún lo tomaba prestado de `split_epoch(&raw)`
   (`E0505`). Se materializa `body.to_string()` antes de construir el struct.

Ambos desbloquean el `cargo test` completo; la fijación exacta de `libc` +
`Cargo.lock` sigue pendiente como trabajo de CI (NIT-6).

### 4.8 Correcciones latentes destapadas al ejecutar los tests

La rama de Sprint 1 nunca se había compilado, así que el primer `cargo test`
real destapó fallos preexistentes:

- `Dependency::version_satisfied` devolvía `true` para un `><` sin versión. Ahora
  un checksum-dependency no se satisface por versión (`index.rs:376-386`),
  coherente con `matches_single`.
- El solver descartaba el error del hijo al probar candidatos y devolvía
  `Unsatisfiable` en lugar de `Conflict`; ahora propaga el último error
  (`resolver.rs:322-333`). Esto hace pasar `detects_conflicts` y
  `detects_conflicts_regardless_of_order`.
- Dos tests preexistentes tenían expectativas erróneas:
  - `install_if_all_tokens_are_conditions` afirmaba que bastaba `docs` cuando el
    campo exige también `abuild=3.18.0-r0` (conjunción); se corrigió el test.
  - `zram_size_is_quarter_capped_and_aligned` usaba `2_048_000 kB` (≈500 MiB de
    cuarto) pero esperaba 512 MiB; se usa `2_097_152 kB` (2 GiB) para alcanzar
    el tope real de 512 MiB.

---

## 5. `kernel/` — build y USB (NIT-R2/R3/R5)

### 5.1 NIT-R2 — SquashFS sólo zstd

`kernel/configs/tinyalpine.config` deja `CONFIG_SQUASHFS=y` y
`CONFIG_SQUASHFS_ZSTD=y`, y marca explícitamente
`# CONFIG_SQUASHFS_XZ/LZ4/ZLIB is not set`. `kernel/build.sh` (asserts en
`:190-200,340-350`) falla si el `.config` final habilita otro descompresor.

### 5.2 NIT-R3 — validación de ISO híbrida

`kernel/make-usb.sh` incorpora `has_el_torito_id` (`:71`) y
`check_hybrid_iso` (`:78`):

- Busca el volume descriptor El Torito (`CD001` + id `EL TORITO SPECIFICATION`).
- Exige además un arranque EFI: entrada de plataforma `0xEF` en el catálogo de
  arranque **o** cabecera GPT `EFI PART` en LBA 1 (`:113`).
- Si no es híbrida, aborta con código 4 y sugiere `--force-iso` (`:156`).

La comprobación de dispositivo de bloque (escritura a disco entero) se mantiene
después de la validación de la imagen.

### 5.3 NIT-R5 — `modules.dep`

`kernel/build.sh` (`:405-420`): si existe `depmod`, ejecuta
`depmod -b "$STAGE" "$VERSION"` y verifica que aparezca `modules.dep`; si no
existe, **aborta** con mensaje claro salvo `TINYALPINE_ALLOW_NO_DEPMOD=1`
(entonces avisa de que los módulos no autocargan). Ya no se empaqueta un
`/lib/modules` sin dependencias resueltas de forma silenciosa.

### 5.4 Verificación

- `bash -n` sobre los cuatro scripts de `kernel/`: OK.
- `python3 -m py_compile kernel/extract-iso.py`: OK.
- `bash kernel/build.sh --check`: informa del fragmento y de las herramientas;
  los asserts SquashFS pasan. `depmod`/`flex`/`bison` no están en el host, lo que
  es precisamente el caso que ahora se detecta explícitamente.
- `make-usb.sh` probado con ISOs sintéticas:
  - ISO sólo ISO9660 → `WARN: no El Torito` + `UNSAFE ... use --force-iso`
    (exit 4).
  - ISO con El Torito + entrada EFI → `hybrid El Torito/EFI boot structure OK`
    y luego rechaza `/dev/null` por no ser dispositivo de bloque (exit 4).
  - `--force-iso` salta la comprobación de híbrida y llega a la de dispositivo.

---

## 6. Verificación ejecutada (real)

| Comprobación | Comando | Resultado |
|---|---|---|
| Sintaxis scripts | `bash -n kernel/*.sh` | OK (4/4) |
| Python | `python3 -m py_compile kernel/extract-iso.py` | OK |
| SPDX | `head`/grep en todos los ficheros tocados | GPL-3.0-or-later presente (shebang + línea 2 en scripts) |
| Tests `tiny-persist` | `cargo test --bin tiny-persist` (crate mínimo `libc` y workspace) | **7 passed; 0 failed** |
| Tests workspace | `cargo test --target x86_64-alpine-linux-musl` | **65 passed; 0 failed** (init 8, tiny-apk 50, tiny-persist 7) |
| Asserts kernel | `kernel/build.sh --check` | fragmento SquashFS OK |

El `cargo test` completo del workspace compiló y ejecutó los tres binarios:
**65 tests, 0 fallos** (`TEST_RC=0`). Comando reproducible:

```sh
docker run --rm --memory=1200m --memory-swap=2000m \
  -v /home/usb/tinyalpine-worktrees/feat-sprint2-hardening:/src:ro \
  -e CARGO_BUILD_JOBS=1 -e CARGO_TARGET_DIR=/tmp/target \
  alpine:3.22 sh -c '
    apk add --no-cache rust cargo musl-dev &&
    cp -a /src/core-rs /tmp/core-rs && cd /tmp/core-rs &&
    cargo test --target x86_64-alpine-linux-musl --no-fail-fast'
```

---

## 7. Presupuesto de memoria (streaming `.apk`)

| Fase | Antes | Ahora |
|---|---|---|
| `ApkContainer::open` | `fs::read` = tamaño comprimido (hasta 100+ MB) | ≤ 16.3 MiB fijos |
| Extracción de datos | tar temporal en disco | igual (sin cambio) |
| Verificación de firma | control en RAM (pequeño) | igual |
| Índice `APKINDEX` | completo en RAM | igual (pequeño) |

El nuevo tope de 16 MiB acota además un `.apk` malicioso con metadatos
gigantes (antes podía crecer sin límite dentro del miembro de control).

---

## 8. Riesgos residuales

1. **SHA-1** en firmas apk v2: débil criptográficamente, pero es el formato de
   apk 2.x y se mantiene por compatibilidad.
2. **`><` checksum** depende de la codificación `C:` (`Q1`/`Q2`); paquetes v3/ADB
   no se cubren.
3. **Propagación de conflictos** con grupos OR es básica: se evalúa la
   alternativa primaria/OR para satisfacción, sin un solver de conflictos OR
   completo.
4. **Detección de ISO híbrida** es estricta; layouts BIOS/EFI atípicos pueden
   requerir `--force-iso` (escape conservado y documentado).
5. **`depmod` ausente** aborta el build (intencional); `TINYALPINE_ALLOW_NO_DEPMOD=1`
   permite continuar a sabiendas de que no habrá autocarga de módulos.
6. **Toolchain**: Alpine trae `rust` nativo `x86_64-alpine-linux-musl`; CI debe
   fijar `libc` + `Cargo.lock` (NIT-6) para reproducibilidad. Los tests pasan con
   `--target x86_64-alpine-linux-musl`, no con el triple del `config.toml`.
7. `split_apk_members` conserva una variante en memoria para tests; `open` ya no
   la usa (sólo genera warnings `dead_code` en el binario).

---

## 9. Criterios de cierre

- [x] M1–M3 de `core-rust-init` (persistencia) corregidos.
- [x] M1–M5 de `feat/tiny-apk` corregidos.
- [x] NIT-R2, NIT-R3, NIT-R5 de `kernel-builder` corregidos.
- [x] SPDX `GPL-3.0-or-later` en todos los ficheros tocados.
- [x] Sin binarios >1 MB ni artefactos de build versionados.
- [x] Sin glibc/systemd/GTK/Qt/Electron.
- [x] `cargo test` completo del workspace: 65 passed, 0 failed.
- [x] Fixes preexistentes de compilación/tests (`init.rs`, `version.rs`,
      `resolver.rs`, dos tests).
- [ ] Fijar `libc` exacto + `Cargo.lock` (NIT-6, trabajo de CI).

---

## 10. Referencias

- `docs/reports/REVIEW-feat-core-rust-init.md` (M1–M3).
- `docs/reports/REVIEW-feat-tiny-apk.md` (M1–M5, N1–N6).
- `docs/reports/REVIEW-feat-kernel-builder.md` (NIT-R1–R6).
- `docs/reports/REPORT-004-core-init.md`, `REPORT-005-tiny-apk.md`,
  `REPORT-003-kernel-build.md`.
- `apk-tools` `src/blob.c`, `src/package.c`, `src/version.c` (GPL-3.0-or-later).
