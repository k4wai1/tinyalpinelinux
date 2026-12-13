<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint2-hardening` (Sprint 2)

- **Rama auditada:** `feat/sprint2-hardening`, base `main` @ `f0c42a4`.
- **Commits:** `ef4c42b`, `77b6d64`, `9f6faf2`, `1983aa9`, `c48026d`, `8eeb4bc`, `a435901`, `2770b19`.
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-sprint2-hardening` (único dominio tocado).
- **Agente:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`).
- **Fecha:** 2026-12-13.
- **Veredicto:** **APPROVED-WITH-NITS**.

---

## 1. Auditoría ejecutada

- `git log --format=full main..HEAD`, `diff --stat` y diff completo de los 8 commits (11 ficheros, +1126/−113).
- Relectura de los NIT originales en `REVIEW-feat-core-rust-init.md:113-143`,
  `REVIEW-feat-tiny-apk.md:99-135` y `REVIEW-feat-kernel-builder.md:65-95`.
- Verificación de los 65 tests **reejecutada** por este revisor en
  `alpine:3.22` (imagen local, `--rm`, `--memory=1200m`, `CARGO_BUILD_JOBS=1`),
  con `cargo test --target x86_64-alpine-linux-musl --no-fail-fast`:
  **8 (init) + 50 (tiny-apk) + 7 (tiny-persist) = 65 passed, 0 failed, RC 0**.
- Compilación adicional de producción con los *rustflags* del proyecto
  (`+crt-static -C opt-level=z -C lto=yes -C strip=symbols`) sobre el triple
  musl nativo de Alpine: `cargo build --release --bins --target
  x86_64-alpine-linux-musl` → **BUILD_RC=0** (~4 m 41 s). El perfil `dev`
  con `lto=yes` sigue siendo incompatible con `embed-bitcode=no` (limitación
  conocida y documentada en REPORT-006 §2/§4.7).
- `bash -n kernel/*.sh` → 4/4 OK. `git diff --name-only main..HEAD` → sólo
  `core-rs/`, `kernel/` y `docs/reports/REPORT-006`. Sin binarios >1 MB
  (fichero rastreado mayor: 56 KB de código fuente), sin secretos y con
  SPDX `GPL-3.0-or-later` en los 11 ficheros tocados. Trailers
  `builder/deepseek/PENDING` presentes en los 8 commits.

---

## 2. Checklist NIT → estado

| Origen / ID | Estado | Evidencia (archivo:línea) |
|---|---|---|
| core-init **M1** allowlist MANIFEST | **PARCIAL** | `core-rs/src/bin/tiny-persist.rs:189-202` (`validate_mutable_rel`), llamada en `:467` y en los tres caminos de restore `:714,747,838`; filtro de backup en `:490`. Falta `etc/ld.so.preload`: `etc` está en `MUTABLE_PATHS` (`:24`) y no en `EXCLUDED_PATHS` (`:33-39`). Ver hallazgo M-1. |
| core-init **M2** symlink parents / TOCTOU | **CERRADO** | `tiny-persist.rs:213-258` (`open_parent_dir` desde `/`, `O_NOFOLLOW\|O_DIRECTORY` en **todos** los componentes salvo el último, incluido el primero) y operaciones `*at` en `:260-308,709-871`. `ensure_no_symlink_parents` desaparece. |
| core-init **M3** `set_permissions` silencioso | **CERRADO** | `tiny-persist.rs:731-737` (directorios) y `:802-810` (ficheros): `fchmod` con `?` equivalente y limpieza del temporal; ya no hay `let _ =`. |
| tiny-apk **M1** firma fail-closed | **CERRADO** | `tiny-apk.rs:101,125,176` + `enforce_signature` `:377-391`; override `--allow-unsigned` en `:540`. `add` reverifica el índice cacheado (`:172-179`). |
| tiny-apk **M2** `repo_tag`/`StableOnly` | **CERRADO** | `tiny-apk.rs:395-425` conserva la serie (`v3.25-main`, `edge-main`); `resolver.rs:561-569` rechaza tags con `edge`/`testing`; tests `tiny-apk.rs:602-631`. |
| tiny-apk **M3** streaming `.apk` | **CERRADO** | `container.rs:280-393` (`read_gzip_member_stream`), `:92,338` (tope 16 MiB), `:396-431` (hash por rangos de 64 KiB), `:943-975` (`open` sin `fs::read`). Pico medible ≈16.3 MiB, independiente del tamaño del paquete. |
| tiny-apk **M4** saneo de `key_name` | **CERRADO** | `container.rs:1030-1045` (`validate_key_name`), aplicado en `:991` (`verify_signature`) y `:1079` (`verify_index_signature`). |
| tiny-apk **M5** OR `a,b` y `><` | **CERRADO** (con salvedad L-2) | `index.rs:264-380` (`Dependency.or`, `checksum`, `alternatives()`), `DepOp::Checksum` `:214-250`; `resolver.rs:149-171,512-540`. |
| kernel **NIT-R2** SquashFS zstd | **CERRADO** | `kernel/configs/tinyalpine.config:106-112`; `build.sh:194-199` (fragmento) y `:345-355` (`.config` final). |
| kernel **NIT-R3** ISO híbrida | **PARCIAL / REGRESIÓN** | `kernel/make-usb.sh:71-120,150-157`: comprueba El Torito + EFI/GPT, pero el indicador de arranque está invertido. Ver hallazgo **H-1**. |
| kernel **NIT-R5** `modules.dep` | **CERRADO** | `kernel/build.sh:401-419`: `depmod -b` + verificación de `modules.dep`; aborta salvo `TINYALPINE_ALLOW_NO_DEPMOD=1`. |
| build **NIT-6** libc / E0505 | **CERRADO** | `init.rs:506,535` (`ioctl ... as _`); `version.rs:129-134` (`body` materializado). Confirmado por la compilación musl real de este revisor. |
| NIT-R1/R4/R6, N1/N2 | Fuera de alcance | No reclamados como cerrados en REPORT-006. |

---

## 3. Hallazgos por severidad

### ALTO — H-1: indicador de arranque El Torito invertido en `make-usb.sh`

`kernel/make-usb.sh:99-109` acepta como «entrada arrancable» sólo el valor
decimal `136` (`0x88`) y descarta el resto; además ignora explícitamente las
entradas de sección. Según la especificación El Torito, el byte 0 de la entrada
*initial/default* vale **`0x88` = NO arrancable** y **`0x98` (152) = arrancable**;
en las entradas de sección, `0x91` (145) es arrancable. El byte 1 de la entrada
de validación sí es la plataforma (`0x00` BIOS, `0xEF` EFI), que el código sí
interpreta bien.

Consecuencias reales:

- **Falso negativo:** una ISO híbrida normal (ISOLINUX/GRUB: validación `0x01` +
  default `0x98`) no activa `has_boot` y `make-usb.sh` la rechaza con
  `exit 4` salvo `--force-iso`. Es una regresión funcional respecto a Sprint 1,
  donde sólo se validaba `CD001`.
- **Falso positivo:** un catálogo con entradas `0x88` (no arrancables) más una
  entrada EFI/GPT pasa la comprobación «bootable».

El informe REPORT-006 `:242-247` afirma haber validado con «ISO con El Torito +
entrada EFI → OK», pero el caso sintético parece codificar `136` como
arrancable, por lo que el test se autocorrabora y no cubre una ISO real.

*Corrección recomendada:* tratar `152` (`0x98`) y `145` (`0x91`) como entradas
arrancables, `136` (`0x88`) como no arrancable, y validar la firma `55 AA` y el
checksum de la entrada de validación. No activa `BLOCKED` porque no es una de
las cuatro causas permitidas por AGENTS.md §3 (no es un fallo de arranque QEMU
observado; el arranque con `--force-iso` funciona), pero debe corregirse antes
de confiar en el validador.

### MEDIO — M-1: M1 queda abierto para `/etc/ld.so.preload`

`tiny-persist.rs:23-39` define `MUTABLE_PATHS = [etc, root, home, var/lib,
var/log, var/spool, var/cache/apk]` y `EXCLUDED_PATHS` no incluye ficheros
sensibles de `/etc`. `validate_mutable_rel` (`:189-202`) por tanto **acepta**
`etc/ld.so.preload` (y, p. ej., `etc/profile.d/x`, `etc/ssl/openssl.cnf`).
El NIT original (`REVIEW-feat-core-rust-init.md:113-118`) citaba
explícitamente `etc/ld.so.preload` como ejemplo a rechazar, y el propio
comentario del código (`:187-188`) afirma lo contrario de lo que hace.
REPORT-006 `:73` también afirma que se rechaza: **inexacto**.

*Corrección recomendada:* añadir al menos `etc/ld.so.preload` a
`EXCLUDED_PATHS` (o lista blanca de ficheros de `/etc` permitidos) y un test
regresión. Impacto limitado: requiere un `MANIFEST` ya manipulado en el medio
persistente, pero es precisamente el escenario del NIT.

### BAJO — M-2: inexactitudes documentales

- `docs/reports/REPORT-006-hardening-and-build.md:73` — `etc/ld.so.preload`
  «se rechaza»: falso (ver M-1).
- `REPORT-006:75-76` — afirma que `validate_mutable_rel` se usa en
  `backup_entries`; en realidad `:490` aplica directamente `is_mutable` y
  `is_excluded` (equivalente en la práctica, pero no es la función citada).
- `REPORT-006:82` — cita `ensure_no_symlink_parents`, función eliminada; el
  sustituto es `open_parent_dir` (`:220`).
- `core-rs/src/apk/container.rs:28-35` — documentación del módulo todavía dice
  que «member splitting currently reads the package into memory» y habla de un
  «future streaming splitter»: **obsoleta** tras el commit `1983aa9`.
  El resto de métricas y salidas de REPORT-006 (65 tests, 8/50/7,
  ≈16.3 MiB, códigos de salida) se han contrastado y son veraces.

### BAJO — L-1: ventana residual en `install_dirs`

`tiny-persist.rs:718-737` ejecuta `mkdirat` → `openat_dir` → `fchmod`. Un proceso
con escritura en el directorio padre podría sustituir `name` entre `mkdirat` y
`openat_dir`, haciendo que `fchmod` se aplique a otro objeto. Los componentes
padre ya están protegidos con `O_NOFOLLOW`; queda el último componente.
Mitigación futura: comparar `fstat` del descriptor con `fstatat` fresco, o
`openat2(RESOLVE_NO_SYMLINKS)`. No es regresión (mejora clara sobre M2).

### BAJO — L-2: comparación de checksum exacta

`resolver.rs:519-521` compara la cadena codificada (`Q1…`) byte a byte, de modo
que una dependencia `><Q2…` no iguala un `C:` `Q1…` aunque el digest sea el
mismo. Ya declarado como riesgo residual en REPORT-006 §8.2.

### BAJO — L-3: cobertura del triple exacto y fijación de toolchain

Los tests y el build de producción se ejecutaron con el triple musl nativo de
Alpine (`x86_64-alpine-linux-musl`), no con `x86_64-unknown-linux-musl` de
`core-rs/.cargo/config.toml`; los *rustflags* del proyecto se aplicaron
explícitamente en el build de release y pasaron. Queda pendiente fijar `libc` +
`Cargo.lock` (REPORT-006 §9, única casilla sin marcar).

### BAJO — L-4: invalidación de caché por `repo_tag`

El prefijo de serie cambia las claves de caché (`main` → `v3.25-main`,
`edge/main` → `edge-main`): los índices cacheados con el tag antiguo quedan
huérfanos y se descargan de nuevo. Comportamiento correcto pero conviene
documentarlo o limpiar la caché al actualizar.

---

## 4. General checks

| Check | Resultado |
|---|---|
| SPDX GPL-3.0-or-later en todos los ficheros nuevos/modificados | OK (11/11; REPORT-006 con comentario HTML) |
| Sin bloatware (glibc/systemd/GTK/Qt/Electron), sin nuevas dependencias | OK (`Cargo.toml` sin cambios) |
| RAM/streaming | OK: `.apk` sin `fs::read`, metadatos ≤16 MiB + 3×64 KiB, datos a disco |
| Veracidad REPORT-006 | Tests/build/métricas confirmados; 4 inexactitudes documentales (M-2) |
| Bugs introducidos (off-by-one, panics, API, resolver/checksum) | Sin panics ni off-by-one nuevos; único cambio de comportamiento del resolver relevante es la propagación del último error (`resolver.rs:309-315`), intencionada y cubierta por tests |
| Higiene (binarios >1 MB, secretos, rutas fuera de dominio, trailers) | OK |

**No se activa ninguno de los cuatro disparadores de `BLOCKED`:** no hay
violación GPLv2, la compilación musl de release pasa, no hay fallo de arranque
QEMU observado y el pico de RAM disminuye respecto a Sprint 1.

---

## 5. Veredicto

**APPROVED-WITH-NITS.** La rama es apta para merge: los 12 NITs de seguridad,
memoria y kernel están cerrados o sustancialmente cerrados, los 65 tests pasan
y la compilación musl de producción funciona. Antes de usar `make-usb.sh` con
ISOs reales debe corregirse **H-1**; **M-1** debe encolarse como corrección de
seguridad inmediata. El resto son nits documentales/de robustez.
