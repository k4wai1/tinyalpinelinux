<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `research/alpine-musl-apk` (hy4-B)

- **Rama auditada:** `research/alpine-musl-apk` (worktree `../tinyalpine-worktrees/research-alpine-musl-apk`)
- **Base:** `main` (merge-base)
- **Commits auditados:** `af51aa22077ec40ede509f390aecfb351e199314`, `72c53900c6e70de2258d9b436ac05af43a740cde`
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-12
- **Veredicto:** **APPROVED-WITH-NITS**

---

## 1. Resumen

Se auditan los 2 commits del builder: 11 archivos nuevos, 2 244 líneas, todos
dentro de `core-rs/tiny-apk/` y `docs/reports/`. La entrega es **investigación +
diseño + stubs Rust** (sin compilación, declarada explícitamente), coherente con
el Sprint 0 de `AGENTS.md` (Tarea Paralela 2).

Los cuatro puntos críticos **pasan**. No hay ninguna condición de `BLOCKED`:
no hay violación GPLv2, no hay fallo de compilación musl (no se intentó; está
declarado como fuera de alcance en esta fase), no hay arranque QEMU que haya
fallado y no hay exceso de RAM: el diseño prohíbe explícitamente descomprimir
`.apk` en `tmpfs`.

Además, las afirmaciones técnicas clave de `REPORT-002` se han **verificado
empíricamente** con los artefactos reales en `/tmp/opencode/alpine-audit`,
usando el propio `tools/apk-inspect.py` y `openssl`: streams gzip, RSA-4096/SHA-1,
`C:`/`Z:`/`datahash`, recuento y campos de `APKINDEX`, y hashes de los
minirootfs. Todo coincide.

---

## 2. Checklist de los 4 puntos críticos

### 2.1 GPLv2 — **PASS**

| Evidencia | Resultado |
|---|---|
| `core-rs/tiny-apk/Cargo.toml:1`, `src/{lib,index,version,container,resolver,layer,mutable}.rs:1`, `tools/apk-inspect.py:2`, `DESIGN.md:1`, `docs/reports/REPORT-002-alpine-apk-bridge.md:1` | Cabecera `SPDX-License-Identifier: GPL-3.0-or-later` presente en **los 11/11** archivos nuevos |
| `core-rs/tiny-apk/Cargo.toml:5` | `license = "GPL-3.0-or-later"` en el manifiesto |
| `core-rs/tiny-apk/Cargo.toml:25` | `[dependencies]` vacío → **ninguna** dependencia declarada incompatible |
| `core-rs/tiny-apk/Cargo.toml:18-23` | Dependencias *previstas* (`flate2`, `tar`, `sha1`/`sha2`, `rsa`, `base64`, `rusqlite`) — MIT/Apache-2.0/ISC/dominio público, todas compatibles con GPLv2; no se menciona ninguna crate GPLv3-only |
| Diff completo (`git diff main..HEAD`) | No hay código vendido ni bloques licenciados bajo otra licencia |

### 2.2 Sin bloatware / target musl — **PASS**

| Evidencia | Resultado |
|---|---|
| `core-rs/tiny-apk/Cargo.toml:14-16` | Target declarado `x86_64-unknown-linux-musl` con `-C target-feature=+crt-static`, `opt-level=z`, `lto`, `strip=symbols` |
| `core-rs/tiny-apk/Cargo.toml:8` | `publish = false` |
| `src/lib.rs:19-20` | `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]`; el código usa `core`/`std`, sin FFI a libc del sistema ni `extern "C"` |
| `core-rs/tiny-apk/DESIGN.md:21` | Prohibición explícita de `glibc`, `systemd`, `GTK`, `Qt`, `Electron` |
| `git grep -inE 'glibc|systemd|GTK|Qt|Electron' main..HEAD` | Única aparición: la línea de **prohibición** en `DESIGN.md:21`; ningún uso |

> Nota: el target está documentado en comentarios del manifiesto, no fijado en
> `.cargo/config.toml` (ver N1).

### 2.3 RAM / almacenamiento — **PASS**

| Evidencia | Resultado |
|---|---|
| `core-rs/tiny-apk/DESIGN.md:13-14,23,44-45` | Cada paquete/grupo → imagen **SquashFS (zstd)** de solo lectura, montada con `loop,ro` y compuesta con **OverlayFS**; extracción del `data.tar` a **staging en disco**, nunca `tmpfs`/`/` |
| `core-rs/tiny-apk/src/layer.rs:37-54` | `mksquashfs_argv()` genera `mksquashfs <staging> <img> -comp zstd -noappend -all-root`, **offline** en el host de build |
| `core-rs/tiny-apk/src/layer.rs:103-128` | `overlay_options()`: `lowerdir=A:B:C,upperdir=U,workdir=W`, orden de prioridad preservado (test en `layer.rs:137-166`) |
| `core-rs/tiny-apk/src/mutable.rs:11-60` | Tabla `MUTABLE_PATHS`: `/run`, `/var/run`, `/tmp`, sockets → `Ephemeral`/`Volatile`; `/etc`, `/var/lib` → `Persistent`; `/lib/apk/db` → `Persistent` con gestión dedicada |
| `core-rs/tiny-apk/src/container.rs:150-166` | `ApkContainer` guarda **rangos** de bytes comprimidos, no el contenido descomprimido, para no cargar paquetes en RAM |
| `docs/reports/REPORT-002-alpine-apk-bridge.md:226-246,319-320` | Pipeline build-time, `mksquashfs` offline; riesgo RAM #7 documentado |
| `git ls-tree -r -l HEAD` | Ningún binario grande: blob máximo 17 037 B (`REPORT-002`); 11 blobs nuevos, todos texto < 16 KB |

Coherente con el presupuesto de 130 MB en reposo: la raíz de solo lectura está
comprimida en SquashFS y el `upperdir` mutable es el único consumidor de RAM
(zram/tmpfs), sin extracción de `.apk` en memoria.

### 2.4 Veracidad técnica de `REPORT-002` — **PASS (verificado empíricamente)**

Artefactos presentes en `/tmp/opencode/alpine-audit`. Comandos ejecutados:
`apk-inspect.py apk/index`, `openssl rsa/dgst`, `sha256sum`, `grep` sobre
`APKINDEX` y `/lib/apk/db/installed`.

| Afirmación del informe | Evidencia de verificación | Resultado |
|---|---|---|
| `.apk` v2 = 3 miembros gzip (719/527/55 513 B comprimidos), firma de 512 B | `REPORT-002:95-105`; `apk-inspect.py` sobre `zlib-1.4-r0.apk`: `miembros gzip: 3`, tamaños idénticos | ✔ |
| `APKINDEX.tar.gz` = 2 miembros, `DESCRIPTION = v3.25.0-149-gbb75373d209`, 6 100 paquetes, códigos `A C D I L P S T U V c i k m o p t` | `REPORT-002:122-130`; `apk-inspect.py index APKINDEX-main.tar.gz`: exactamente esos valores | ✔ |
| RSA-4096, firma PKCS#1 v1.5 + SHA-1 sobre **bytes comprimidos** (control en `.apk`, datos en índice) | `REPORT-002:110-120`; `openssl rsa -pubin -text` → `Public-Key: (4096 bit)`; `openssl dgst -sha1 -verify ... ctrl_compressed.bin` → `Verified OK`; sobre sin comprimir → `Verification failure`; índice → `Verified OK` | ✔ |
| SHA-256 sobre el stream comprimido **no** verifica | `openssl dgst -sha256 -verify ... ctrl_compressed.bin` → `Verification failure` (`REPORT-002:118`) | ✔ |
| `C:` de zlib = `Q1qDG2JUDatFRrLWszVx3sU+o38Qo=` = `Q1`+b64(sha1(control comprimido)) | `REPORT-002:143`; `apk-inspect.py` imprime el mismo valor **y** el `APKINDEX` real contiene `C:Q1qDG2JUDatFRrLWszVx3sU+o38Qo=` para `P:zlib` | ✔ |
| `Z:` = `Q1`+b64(sha1(contenido del fichero)) | `REPORT-002:144`; `/lib/apk/db/installed` da `Z:Q1SIGVUujIkd6nUNqyTlUie30Kh/c=` para busybox y `sha1sum` del `busybox` extraído produce el mismo digest | ✔ |
| `datahash` = sha256(datos **comprimitos**) | `REPORT-002:140,145-149`; `apk-inspect.py`: calculado `770e5eadd...` == declarado `770e5eadd...` → `OK` | ✔ |
| Hashes SHA-256 y tamaños de minirootfs/paquetes | `REPORT-002:42-49`; `sha256sum` coincide para stable (`2ca566ad...`, 3 715 252 B), edge (`a88cfe93...`, 3 715 241 B), zlib (`c81f2e58...`, 56 759 B) y alpine-keys (`7da53029...`, 12 200 B) | ✔ |
| Base = `musl/busybox/apk-tools/baselayout/keys/release`, apk-tools 3.0.11, 3 claves RSA, `world` de 6 paquetes | `REPORT-002:63-84`; verificado en `rootfs-stable/etc/apk/{world,keys}` y `/lib/apk/db/installed` | ✔ |

No se encontró ninguna afirmación falsa o sobredimensionada en el informe.

---

## 3. Hallazgos por severidad

### BLOCKED — ninguno

No se da ninguna de las cuatro condiciones que detienen el merge (GPLv2, fallo
de compilación musl, fallo de arranque en QEMU, exceso grave de RAM).

### NITS — mejoras menores (no frenan el merge)

- **N1 — Target musl no fijado en la configuración de Cargo** (`Cargo.toml:14-16`).
  El target y los `RUSTFLAGS` están sólo en comentarios; un `cargo build` sin
  `--target` en Sprint 1 compilaría contra glibc del host. Recomendación: añadir
  `.cargo/config.toml` con `[build] target = "x86_64-unknown-linux-musl"` y los
  `rustflags` cuando se habilite la toolchain.
- **N2 — Stubs `unimplemented!()` con dependencias sin declarar**
  (`container.rs:196,204,211`, `resolver.rs:149`, `Cargo.toml:25`). Esperado en
  fase de diseño y documentado, pero `cargo build` tendría éxito con funciones
  que hacen *panic* en runtime. Recomendación: exponerlas tras un `feature` o
  marcarlas `#[deprecated]`/con `todo!()` ya desde el primer commit de código.
- **N3 — Semántica de `install_if` aproximada** (`index.rs:368-377`). La
  heurística "primer token = disparador, resto = condiciones" no refleja
  exactamente apk (todos los tokens son condiciones de instalación). Está
  declarado como heurística; afinar con golden tests en Sprint 1.
- **N4 — `AlpineVersion` sin soporte de epoch `N:`** (`version.rs:80-114`).
  Verificado que hoy no hay ningún `V:` con `:` en el índice v3.25 main, y el
  informe lo declara (`REPORT-002:212`), pero el parseo degrada silenciosamente.
  Añadir golden tests contra `apk version -t` (pendiente ya en `REPORT-002:338`).
- **N5 — `Checksum::parse` ignora el carácter de longitud** (`index.rs:61`) y
  `base64_decode_20` fija 20 bytes. Correcto para `Q1`/SHA-1 v2, pero rechaza
  cualquier otro algoritmo; documentar el contrato explícitamente.
- **N6 — Fecha del informe** (`REPORT-002:7`): `2026-12-13`, mientras los
  artefactos auditados llevan fecha 2026-12-12. Ajustar por precisión.

### INFO (no accionables en esta rama)

- No se ha podido compilar ni arrancar en QEMU: el host no tiene `rustc`/`cargo`
  ni target musl (`REPORT-002:16-30`). Está declarado y es propio del Sprint 0;
  no cuenta como fallo. Queda como criterio de cierre del Sprint 1
  (`REPORT-002:352`).
- Sin binarios grandes (blob máx. 17 KB), sin secretos, sin rutas fuera de
  `core-rs/` y `docs/reports/`, sin archivos de scratch. `git status` limpio.
- Trailers de ambos commits verificados: `Agent-Role: builder`,
  `Agent-Model: deepseek`, `Review-Status: PENDING` ✔.

---

## 4. Veredicto

**APPROVED-WITH-NITS.** La rama es apta para fusión en `integration`: cumple
GPLv2, no introduce bloatware, respeta el target musl y el presupuesto de RAM,
y el informe es técnicamente veraz frente a los artefactos reales. Los seis NITS
se encolan como tareas del Sprint 1 (`feat/tiny-apk`) sin frenar el avance.

Commit de revisión: `docs/reports/REVIEW-research-alpine-musl-apk.md`.

Agent-Role: reviewer
Agent-Model: hy4
Review-Status: APPROVED-WITH-NITS
