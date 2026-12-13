<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/tiny-apk` (Sprint 1, Dominio B)

- **Rama:** `feat/tiny-apk`
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-tiny-apk`
- **Base:** `main` @ `b0d43fd`
- **Commits auditados:** `8f1b84d`, `f13d6cb`, `0690178`
- **Rol:** reviewer (`Agent-Model: hy4`)
- **Veredicto:** **APPROVED-WITH-NITS**

---

## 1. Alcance y método

Se revisaron `git log --format=full main..HEAD`, `git diff --stat main..HEAD` y el
diff completo de los 8 archivos añadidos (5 070 inserciones). No se modificó
ningún archivo del builder; la única escritura de esta revisión es el presente
informe. No hay toolchain Rust/target musl en el host: **no se ha contabilizado
la ausencia de compilación como fallo de compilación musl**; la corrección se
evaluó estáticamente y contrastando con `apk-tools/src/version.c` (fuente
 upstream, GPL-3.0-or-later) y los artefactos reales citados en REPORT-002.

`git status --short` limpio antes de la revisión. Trailers de los tres commits:
`Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING`
(verificados en los tres; correctos para código aún no aprobado).

---

## 2. Checklist de auditoría (evidencia `archivo:línea`)

### 2.1 GPLv2 y licencias — ✅ CUMPLE

| Comprobación | Evidencia |
|---|---|
| SPDX en todos los `.rs` nuevos | `core-rs/src/apk/mod.rs:1`, `version.rs:1`, `index.rs:1`, `container.rs:1`, `resolver.rs:1`, `layer.rs:1`, `mutable.rs:1`, `core-rs/src/bin/tiny-apk.rs:1` — todos `// SPDX-License-Identifier: GPL-3.0-or-later` |
| SPDX en el informe | `docs/reports/REPORT-005-tiny-apk.md:1` (`<!-- SPDX-License-Identifier: GPL-3.0-or-later -->`) |
| De compatibilidad declaradas | `REPORT-005-tiny-apk.md:228-231`: `flate2`, `sha1`, `sha2`, `rsa` son duales `MIT OR Apache-2.0`; se toma MIT (compatible con GPLv2). Bloque exacto en `:204-215`. |
| Origen GPLv2 upstream acreditado | `version.rs:4-5` y `REPORT-005:41-42` citan `apk-tools/src/version.c` (GPL-3.0-or-later). |
| Sin dependencias GPL-incompatibles | No se usan `reqwest`, `serde`, `tar`, `base64` (`REPORT-005:232-233`); sólo std + las cuatro crates citadas. |
| Sin binarios >1 MB / secretos | `find . -size +1M` → vacío; búsqueda de `BEGIN RSA|PRIVATE`, `AKIA`, `ghp_`, `password`, `secret`, `api_key` → sin hallazgos reales (sólo coincidencias de la palabra «token» en el tokenizer). |

### 2.2 Musl / ausencia de bloatware — ✅ CUMPLE

| Comprobación | Evidencia |
|---|---|
| Target único musl | `REPORT-005-tiny-apk.md:234-239`: `RUSTFLAGS="-C target-feature=+crt-static -C opt-level=z -C lto=yes -C strip=symbols" cargo build --release --target x86_64-unknown-linux-musl --bin tiny-apk` |
| Sin glibc/systemd/GTK/Qt/Electron | Ninguna referencia en los 8 archivos; no se enlaza cliente HTTP (`bin/tiny-apk.rs:19-20`). |
| Sin libc de sistema enlazada | El código usa sólo `std` + crates Rust puros (`flate2` con `rust_backend`, `REPORT-005:207`); `std::os::unix::fs::chown` es una llamada al kernel, no dependencia de glibc (`container.rs:1132`). |
| Dependencias de ejecución externas | `curl`/`wget` (`bin/tiny-apk.rs:392-408`) y `mksquashfs`/`mount` (`layer.rs:95-120`, `:333-350`). Son herramientas del build host/rootfs Alpine, no bibliotecas enlazadas; documentado en `REPORT-005:309-311`. |

### 2.3 RAM y almacenamiento — ✅ CUMPLE (con NIT)

| Comprobación | Evidencia |
|---|---|
| Staging en disco, nunca tmpfs | `layer.rs:269-281` (`ensure_disk_staging` rechaza `/tmp`, `/run`, `/dev/shm`, `/proc`, `/sys`), `layer.rs:284-296` (`stage_packages` lo invoca), `bin/tiny-apk.rs:157`. |
| Datos no descomprimidos en RAM | `container.rs:821-842`: el miembro de datos se escribe con `io::copy` a un `.tar` temporal **en disco** y se recorre por posiciones con `extract_tar_file` (`:975-1112`). `split_apk_members` (`:145-164`) sólo comprueba la frontera del miembro de datos. |
| SquashFS zstd + loop ro + OverlayFS | `layer.rs:95-107` (`-comp zstd -noappend -all-root`), `:110-120` (`-o loop,ro`), `:186-223` (`lowerdir` ordenado, `upperdir`, `workdir`). |
| Límites de memoria | `read_small_bytes` limita metadatos tar a 1 MiB (`container.rs:1119-1127`); solver acotado `MAX_STEPS=250_000` y `MAX_INSTALL_IF_ROUNDS=16` (`resolver.rs:32-34`). |
| Splitter gzip | `decode_gzip_member` (`:170-268`) valida CRC32 e ISIZE; LOS miembros pequeños (firma/control/índice) se materializan en `Vec`, el de datos no. **NIT:** `ApkContainer::open` hace `fs::read(path)` del `.apk` completo (`:777`), pico transitivo igual al tamaño comprimido; reportado honestamente en `REPORT-005:305-308`. No es un exceso grave para el base ≤130 MB ni para 2 GB en paquetes del core; sí para extensiones de 100+ MB (fuera de Sprint 1). |

### 2.4 Veracidad y corrección — ✅ CUMPLE (con NITs)

| Comprobación | Evidencia |
|---|---|
| Orden END/REVISION | `version.rs:21-22` declara `... COMMIT_HASH < REVISION_NO < END < INVALID`; `:418-445` implementa la comparación con `ca.kind > cb.kind ⇒ Less`, idéntico a `apk-tools/src/version.c::apk_version_compare_fuzzy` (`if (ta->token > tb->token) return APK_VERSION_LESS`). Test `version.rs:493` (`1.0.0 < 1.0.0-r0`). **Verificado contra la fuente upstream**: el informe `REPORT-005:56-58` es correcto, no una intuición. |
| Suffix ranks | `version.rs:68-83` = `alpha0, beta1, pre2, rc3, release4, cvs5, svn6, git7, hg8, p9`; idéntico al enum `SUFFIX_*` upstream. Pre/post-release en `:433-438`. |
| Época | `version.rs:211-223` (`split_epoch`) y `:159-163` (comparada primero); `:536-541` tests. Extensión inocua para v3.25 (sin epochs), documentada en `:12-15`. |
| Checksums Q1/Q2/X1/X2 + marcador | `index.rs:95-119` exige marcador `1`/`2` y valida longitud decoded (20/32 B); `:561-603` base64 propio, `:630-642` hex; tests `:683-697`. |
| `C:` = SHA1(control comprimido) | `container.rs:781-783` + `bin/tiny-apk.rs:234-239` contrasta con `C:` del índice. Valor real de prueba en `REPORT-005:258-261`. |
| `datahash` = SHA256(datos comprimidos) | `container.rs:784-789` sobre `raw[members.data_compressed]`; verificación en `bin/tiny-apk.rs:240-245`. Confirmado empíricamente en `REPORT-002:147` y `REPORT-005:260-261`. |
| Firma RSA | `container.rs:804-819`, `:873-889`, `:910-923`: RSA PKCS#1 v1.5 + SHA-1 sobre bytes **comprimidos**; soporta PEM SPKI y PKCS#1. Validada con openssl en `REPORT-005:264-270`. |
| `install_if` (todos los tokens) | `index.rs:351-381`: `InstallIf::conditions` conserva **todos** los tokens (sin heurística trigger+condiciones) y `is_satisfied_by` usa `.all()`. Aplicación en `resolver.rs:423-458` + fixpoint en `:178-202`; tests `index.rs:721-727` y `resolver.rs:684-710`. |
| Prioridad / provides / conflictos | `resolver.rs:212-227` (repo → `k:` → versión), `:150-175`, `:261-313` (DFS con backtracking, candidatos de mayor a menor preferencia), `:315-354` (conflictos), `:493-519` (`matches_any` ignora el flag `!` para detectar vetados ya seleccionados). Tests `resolver.rs:626-681` (incluye orden-independiente). |
| **`core-rs/Cargo.toml` NO editado** | `git diff --stat main..HEAD` y `git diff main..HEAD -- core-rs/Cargo.toml core-rs/src/lib.rs` → vacíos. `core-rs/Cargo.toml` ni existe en este worktree (propiedad de `feat/core-rust-init`). Confirmado en `REPORT-005:31-33, 201-221`. |
| REPORT-005 §7 bloque exacto | `REPORT-005-tiny-apk.md:199-239`: bloque `[dependencies]` con `flate2`/`sha1`/`sha2`/`rsa`, `[[bin]] tiny-apk`, `pub mod apk;`, notas de features `oid`/`pem`, licencias y comando de build musl. Presente y listo para el Orquestador. |
| Endurecimiento de rutas | `container.rs:1135-1153` (`safe_join` rechaza `..`, absolutos y Prefix), `:1155-1172` (`parents_are_safe` rechaza symlinks intermedios), `:1061-1067` (elimina symlink/dir previo antes de escribir), `:1451-1459` test traversal. Sin `unsafe`, `unwrap`/`expect` sólo en `#[cfg(test)]`. |
| Sin límites de memoria peligrosos | Metadatos ≤1 MiB (`:1119-1127`); tar de datos en disco; solver acotado. Único pico es el `.apk` completo en RAM por `fs::read` (`:777`), documentado. |

### 2.5 Dominio y rutas — ✅ CUMPLE

- Únicas rutas nuevas: `core-rs/src/apk/*.rs`, `core-rs/src/bin/tiny-apk.rs`,
  `docs/reports/REPORT-005-tiny-apk.md` (`git diff --name-status main..HEAD`).
- **No se tocó** `core-rs/tiny-apk/` (stubs/DESIGN/Cargo.toml de la rama de
  investigación) — verificado en el diff.
- No hay archivos scratch/artefactos versionados. Las referencias a
  `/tmp/opencode/...` son documentales (`REPORT-005:245, 347`) o un caso de test
  (`layer.rs:405` comprobando que `/tmp` se rechaza); ningún binario >1 MB.
- `assets/*.svg` aparecen como `D` en `git diff main..HEAD`, pero **no fueron
  borrados por esta rama**: `git log --all --name-status -- assets/` muestra
  sólo el `A` en `7a96ae6` (commit de `main` posterior a `b0d43fd`). Es el
  worktree behind-main; se resuelve con rebase/merge del Orquestador.

---

## 3. Hallazgos por severidad

### Major (no bloqueantes según el protocolo; encolar como tareas futuras)

**M1 — `update`/`index --verify` no fallan con firma ausente o clave missing.**
`bin/tiny-apk.rs:100-110` calcula `status = verify_index_signature(...)` pero
sólo lo imprime; `cmd_index` hace lo mismo en `:121-124`. `cmd_add` lee el
índice cacheado sin reverificarlo (`:163-175`). La integridad de los paquetes
sí se preserva porque `add` verifica cada `.apk` (`:223-233`) y `require_signature`
por defecto es `true` (`:450`), pero un `APKINDEX.tar.gz` manipulado es aceptado
y queda cacheado, abriendo la puerta a DoS/inducción a paquetes firmados por
claves presentes en disco. Corrección: propagar `KeyMissing`/`Missing` como
error salvo `--allow-unsigned`, y reverificar el índice en `add`.

**M2 — `StableOnly` se puede evadir por la construcción del tag de repo.**
`bin/tiny-apk.rs:368-377` (`repo_tag`) toma sólo el último componente de la URL:
`.../edge/main` → tag `main`. El filtro `resolver.rs:535-543` (`repo_allowed`)
examina ese tag, así que un repositorio `edge/main` pasaría como estable. Con
los repos por defecto (`/v3.25/main`, `/v3.25/community`) no se manifiesta, pero
la política de estabilidad no es fiable. Corrección: conservar la URL completa
(o el segmento de versión) en `RepoIndex` y filtrar por ella.

**M3 — Pico de RAM por `.apk` completo en memoria.**
`container.rs:777` (`fs::read(path)`) materializa el paquete comprimido; para
extensiones grandes (toolchains de 100+ MB, citadas en `REPORT-005:305-308`)
el pico es ~100 MB durante la instalación. Está dentro del presupuesto de 2 GB
y el tar de datos nunca se descomprime en RAM (`:821-842`), por lo que **no se
considera exceso grave de RAM**; se recomienda el splitter streaming previsto.

**M4 — `key_name` del `.SIGN.RSA.*` se une al directorio de claves sin
validación.**
`container.rs:808` y `:879` usan `keys_dir.join(&signature.key_name)` con un
nombre controlado por el tar del paquete. Un nombre con `..`/separadores podría
leer una clave pública fuera de `/etc/apk/keys` (matiz: además debe existir una clave
RSA válida en esa ruta). Endurecer con "basename only" + rechazo de `..`.

**M5 — Parser de dependencias sin grupos OR (`a,b`) ni operador `><`.**
`index.rs:273-310` y `:217-228` no reconocen la sintaxis de alternativas
separadas por coma ni el checksum-dep de apk. Un `D:` con `a,b` se parsea como
un único nombre inválido y el resolver lo marca `Unsatisfiable`. No aparece en
las muestras de REPORT-002, pero es una laguna de fidelidad frente a
`apk_version_match`. Encolar con golden tests de `apk version -t`/`apk info`.

### Nit / Informativo

- **N1** `apply_metadata` ignora errores de `chmod`/`chown` (`container.rs:1129-1133`);
  está documentado como *best effort* en `REPORT-005:102-103`, pero conviene
  reportarlo en `ExtractionReport` para modo/propiedad incorrectos.
- **N2** `ensure_disk_staging` admite el override
  `TINYAPK_ALLOW_VOLATILE_STAGING=1` (`layer.rs:269-272`), que permite staging
  en tmpfs; sólo debe usarse en host de build, nunca en el sistema vivo.
- **N3** `IndexEntry::parse_record` sobreescribe `depends`/`provides` en cada
  línea `D:`/`p:` (`index.rs:469-470`) en vez de acumular; tolerable porque
  APKINDEX emite una línea por campo, pero frágil.
- **N4** `build_layer` reutiliza `staging` sin limpiarlo (`layer.rs:307-331`);
  si se llama dos veces con el mismo directorio se arrastran ficheros de la
  capa anterior. La CLI construye una sola capa por invocación.
- **N5** `pax.clear()` en `apply_overrides` (`container.rs:411`) descarta las
  entradas PAX globales (`g`) tras la primera entrada.
- **N6** Rama detrás de `main` (`7a96ae6` añadió `assets/`); el merge limpio
  requiere rebase/merge por parte del Orquestador. No es responsabilidad del
  builder y no toca el dominio de esta rama.
- **I1** Integración pendiente: el Orquestador debe crear `core-rs/Cargo.toml`
  y añadir `pub mod apk;` a `core-rs/src/lib.rs` según `REPORT-005:199-239`
  (no se hizo aquí, por regla de dominio).

---

## 4. Veredicto

**APPROVED-WITH-NITS.** No concurre ninguna de las cuatro condiciones que
obligan a `BLOCKED` según `AGENTS.md` §3: no hay violación GPLv2, no hay fallo
de compilación musl imputable (sin toolchain en el host; corrección estática
favorable), no hay fallo de arranque QEMU en este dominio y no hay exceso grave
de RAM (staging en disco, tar de datos en streaming, solver acotado). La
fidelidad de `version.rs` se contrastó directamente con el `version.c` upstream
y es correcta, incluido el orden `END`/`REVISION_NO` y la extensión `epoch:`.
Los hallazgos M1–M5 y N1–N6 se encolan como mejoras futuras sin frenar el merge.

---

Agent-Role: reviewer
Agent-Model: hy4
Review-Status: APPROVED-WITH-NITS
