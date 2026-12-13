<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/extensions-and-iso` (reauditoría F1–F5, Sprint 2)

- **Rama:** `feat/extensions-and-iso`
- **Base:** `main` @ `484fe02` (relicenciamiento GPL-3.0-or-later)
- **Commits auditados:** `f1cac51` (fix F1–F5 + hardening), `cabbcb1` (merge de `main`), `aeb8fdb` (relicenciamiento de la rama)
- **Revisión anterior:** `f343dc1` → **BLOCKED** por F1
- **Revisor:** `Agent-Role: reviewer`, `Agent-Model: hy4`
- **Fecha:** 2026-12-13
- **Veredicto:** **APPROVED-WITH-NITS**

---

## 1. Alcance y método

Se reauditó el diff `484fe02..HEAD` (26 archivos, todos con SPDX
`GPL-3.0-or-later`), los trailers de los tres commits y el cierre real de los
cinco hallazgos de `f343dc1`, buscando regresiones. No se modificó código,
script ni informe del builder: la única escritura es este archivo.

Validaciones ejecutadas en `/home/usb/tinyalpine-worktrees/feat-extensions-and-iso`
(sin push/checkout/switch/merge y sin tocar el repo padre u otros worktrees):

| Comprobación | Resultado |
|---|---|
| `bash -n` sobre los 9 scripts `.sh` del dominio | 9/9 OK |
| `shellcheck -S warning` | no disponible en el host (no ejecutado) |
| `extensions/tests/negative-guards.sh` | **12/12 passed, 0 failed** (rc=0) |
| `ta_guard_scratch` directo: `/`, `/etc`, `/tmp`, relativa, symlink | 5/5 rc=2 |
| Los 4 scripts con `--clean --scratch <inválido>` | 12/12 rc=2 (3 casos por script) |
| Guard glibc real: `gcc -static -O2 -s` sobre C de prueba | 1 cadena `GLIBC_PRIVATE`, `libc.so.6`, `ld-linux` → **rechazado** (rc=1) |
| Guard musl estático | no reproducible aquí (`musl-gcc` ausente); reportado por el builder, verificado por lógica del guard |
| `grub-script-check` sobre el `grub.cfg` generado por la plantilla corregida | rc=0 |
| `--check` de las 4 herramientas | manifiestos OK; `STATUS: NOT READY`, rc=3; nada instalado |
| SPDX `GPL-3.0-or-later` en los 26 archivos del diff | 26/26; `LICENSE` es GPLv3 (texto "Version 3, 29 June 2007") |
| Blobs >1 MB / `*.iso`,`*.sqfs`,`*.apk` versionados | 0 / 0 |
| Secretos en el diff | 0 (solo las palabras en la tabla de este propio informe) |
| `sudo` en scripts del dominio | 0 |
| Rutas tocadas | `extensions/`, `iso-builder/`, `README.md`, `docs/reports/` — dentro del dominio |

No hay `xorriso`, `mksquashfs`, `qemu-system-x86_64`, OVMF ni `musl-gcc` en
este host. Por tanto **no se repitió** el build de imágenes ISO/SquashFS ni un
arranque real: F1 se valida estáticamente y con `grub-script-check` sobre la
plantilla, y se documenta como pendiente de CI. Tampoco se descargaron imágenes
Docker grandes.

Trailers (`git log --format=full`): `f1cac51` = `builder`/`deepseek`/`PENDING`;
`cabbcb1` = merge sin trailers (normal); `aeb8fdb` = `orchestrator`/`deepseek`/
`APPROVED`. Correctos.

---

## 2. Checklist F1–F5

| # | Hallazgo anterior | Estado | Evidencia (archivo:línea) |
|---|---|---|---|
| F1 | `grub.cfg` UEFI no localizaba el kernel (BLOQUEANTE) | **CERRADO** (boot real pendiente de CI, no bloquea) | `iso-builder/build-iso.sh:248-263` genera `search --no-floppy --set=tiny_root --file /boot/bzImage` (`:255`), fallback `--label "$VOLID"` (`:257`), `set root=$tiny_root` (`:259`) y `linux`/`initrd` (`:260-261`); módulos `search search_label search_fs_file iso9660 fat` en `:271-272`; validación del cfg generado en `:273` y del extraído de la ISO en `:350-353`; helper en `extensions/lib/common.sh:101-116`. `grub-mkstandalone` embebe el cfg en `(memdisk)/boot/grub`, coherente con `efi.img` que solo porta `EFI/BOOT/BOOTX64.EFI` (`:292-298`). Honestidad: `docs/reports/REPORT-008-extensions-iso.md:373-385` declara explícitamente que **no** hubo arranque UEFI y da el comando QEMU/OVMF exacto; reiterado en `:516-520` e `iso-builder/README.md:129-133`. |
| F2 | Guard anti-glibc ineficaz | **CERRADO** | `extensions/lib/common.sh:79-99` (`ta_reject_glibc`): `readelf -d`→`NEEDED`, `readelf -l`→`interpreter` y cadenas `GLIBC_[0-9]/GLIBC_PRIVATE/libc.so.6/ld-linux/GNU C Library`. Llamado en `extensions/docker/build-docker.sh:118`. Reproducido aquí: binario glibc estático con 0 cadenas `GNU C Library` pero con `GLIBC_PRIVATE`/`libc.so.6`/`ld-linux` → rechazado. OpenCode dinámico: `extensions/opencode/build-opencode.sh:122-135` acepta **solo** intérpretes con `ld-musl`; justification en `REPORT-008:210-218` (intérprete ELF es autoritativo; el escaneo de cadenas daría falsos positivos). `REPORT-008:198-203` ya no afirma lo falso. |
| F3 | `rm -rf` sin salvaguardas | **CERRADO** | Guard común `extensions/lib/common.sh:35-77`: ruta absoluta, no symlink, canonicalizada, subdirectorio **estricto** de `/tmp`, `/var/tmp`, `$TMPDIR` o `$HOME`, rc=2. Llamado antes de cualquier borrado en `extensions/docker/build-docker.sh:49` (vs. `:158`,`:178`), `extensions/rust-toolchain/build-rust-toolchain.sh:49` (vs. `:139`,`:205`,`:226`), `extensions/opencode/build-opencode.sh:44` (vs. `:147`,`:190`) e `iso-builder/build-iso.sh:90` (vs. `:92`,`:462-464`). Verificado: `/`, `/etc`, `/tmp` exacto, relativa y symlink → rc=2, incluidos los 4 scripts. Tests en `extensions/tests/negative-guards.sh:46-52`. |
| F4 | Veracidad de licencias de terceros | **PARCIAL** (original cerrado; residual documental) | Cerrado: `gcc`/`g++` GPLv3+ como herramienta separada y OpenCode MIT sin LICENSE en el release → `README.md:141-147`, `extensions/README.md:89-98`, `extensions/opencode/build-opencode.sh:156-163`, `REPORT-008:452-456`. **Residual:** `README.md:136` todavía dice "**GNU General Public License v2.0**" y `:139` enlaza `old-licenses/gpl-2.0.html`; `:141` habla de código "GPL-3.0-or-later-only" (contradicción terminológica). Ver hallazgo MED-1. |
| F5 | `verify_iso` no abortaba si faltaba UEFI | **CERRADO** | `extensions/lib/common.sh:118-128` exige ≥1 entrada BIOS **y** ≥1 UEFI por separado; `iso-builder/build-iso.sh:335-360` la invoca tras verificar `/boot/*`, extraer y revalidar `grub.cfg` y `efi.img`; `REPORT-008:274-278`, `:449-451`. Test negativo en `extensions/tests/negative-guards.sh:73-79`. |

---

## 3. Hallazgos por severidad

### Medio (no bloquea)

- **MED-1 — Residual de relicenciamiento en `README.md`.**
  `README.md:136` afirma "TinyAlpine se distribuye bajo **GNU General Public
  License v2.0**" y `:139` apunta a
  `<https://www.gnu.org/licenses/old-licenses/gpl-2.0.html>`, mientras que
  `LICENSE` es GPLv3 y el SPDX de todo el árbol es `GPL-3.0-or-later`. `:141`
  además dice "código GPL-3.0-or-later-only", etiqueta que no existe.
  Corrección: texto "GNU General Public License v3.0 o posterior" + enlace
  `<https://www.gnu.org/licenses/gpl-3.0.html>` y suprimir "-only".
  No es una violación GPLv3: el texto licenciado y los SPDX son correctos; es
  una afirmación documental falsa, por lo que no activa `BLOCKED`.

### Menores (NIT — no frenan el merge)

- **NIT-1 — Códigos de salida al construir.** La cabecera de
  `extensions/docker/build-docker.sh:18-19` (y equivalentes) documenta 3 =
  herramientas ausentes, pero `ta_require` (`extensions/lib/common.sh:23-31`)
  usa `ta_die` con rc por defecto 1 (`:21`). `--check` sí devuelve 3
  (verificado) y `build-iso.sh:108-121` también; conviene pasar 3 a
  `ta_require` o ajustar la documentación.
- **NIT-2 — `grub-script-check` no está en el pipeline.** `REPORT-008:271` y
  `:370` dicen que el cfg extraído "se validó con `grub-script-check`", pero
  `build-iso.sh` no invoca esa herramienta (solo `ta_check_grub_cfg`, que
  comprueba cadenas). En este host el cfg generado por la plantilla pasó
  `grub-script-check` con rc=0; lack de `xorriso` impidió repetir la extracción.
  Sugerencia: invocarlo en `verify_iso` cuando esté disponible, o redactar el
  informe como validación manual del builder.
- **NIT-3 — `--volume-id` sin escapar.** `iso-builder/build-iso.sh:257` inserta
  `$VOLID` literal en `--label "..."` y `:99` lo usa en la ruta de salida; un
  valor con comillas o `../` podría romper el cfg o escribir fuera de
  `OUT_DIR`. No afecta al valor por defecto `TINYALPINE`.
- **Fuera de dominio (informativo):** `AGENTS.md:23` sigue describiendo
  `LICENSE` como GPL v2.0; `core-rs/tiny-apk/Cargo.toml:18` habla de
  compatibilidad GPLv2. Corresponden al Orquestador / otras ramas, no a esta.

---

## 4. Puntos generales bajo GPL-3.0-or-later

| Punto | Resultado | Evidencia |
|---|---|---|
| SPDX en archivos nuevos | ✅ | 26/26 archivos del diff `484fe02..HEAD` llevan `GPL-3.0-or-later`; `LICENSE` contiene el texto GPLv3. No hay `Cargo.lock` versionado en el árbol, por lo que no hay excepción que documentar aquí (el único registro es la recomendación pendiente en `REVIEW-feat-core-rust-init.md:170-172`, fuera de este dominio). |
| Cero bloatware | ✅ | Sin `glibc`/`systemd`/GTK/Qt/Electron en la base: `extensions/rust-toolchain/packages.txt` usa Alpine musl; `extensions/docker/supervisor/tiny-docker-activate.c:262-315` (flock 262, bind/listen 294-295, spawn 315) mantiene 0 MB de dockerd en reposo; `activate.sh:16-27` solo arma el supervisor; guard de glibc en `build-initramfs.sh:83-98` y en `common.sh:79-99`. |
| RAM / almacenamiento | ✅ | SquashFS zstd RO y determinista (`common.sh:186-205`, `:207-213`); ZRAM zstd temprano (`core-rs/src/bin/init.rs:366-376`, `build-iso.sh:227` con `zswap.enabled=0`); `.apk` extraídos en staging del host y montados como lower, nunca descomprimidos en `/` (`common.sh:172-184`, `iso-builder/build-initramfs.sh:122-135`, `init-media.sh:21-45`); tope duro de embed 128 MiB (`build-iso.sh:49`,`:212-214`). No hay exceso grave de RAM. |
| Veracidad de REPORT-008 | ✅/⚠️ | Tamaños y hashes coherentes con los manifiestos y con lo ejecutado: Docker 71,843,840 B / `9cd952cb…6143a` (`REPORT-008:41`,`:196-197`,`:464` vs `docker/manifest.env:11-13`); OpenCode 124,370,944 B / `a67efd6d…5bfe7c` (`:42`,`:220-223`,`:466` vs `opencode/manifest.env:10-17`); Rust declarado **estimado**, no medido (`:48-50`,`:465`,`:470`). ISO sintética y reproducibilidad presentadas como validación estructural, no como arranque (`:338-385`). Única salvedad: NIT-2 sobre `grub-script-check`. |
| Higiene | ✅ | 0 blobs >1 MB, 0 imágenes/binarios commiteados, 0 secretos, 0 `sudo` en scripts, rutas todas dentro del dominio. |

---

## 5. Veredicto

**APPROVED-WITH-NITS.** Los cinco hallazgos de `f343dc1` están cerrados en el
código (F1, F2, F3, F5) o solo con un residuo documental (F4). F1 está
resuelta de forma razonable: el cfg embebido localiza el ISO9660 con `search
--file`, tiene fallback por etiqueta, fija `root`, declara los módulos
necesarios y se revalida tras extraerlo de la ISO. **No hubo arranque real con
QEMU/OVMF** porque el firmware no está en el host; el builder lo declara
honestamente y documenta el comando exacto: queda como pendiente de CI, no
como bloqueo.

No se da ninguna de las cuatro condiciones que autorizan `BLOCKED` según
`AGENTS.md` §3: no hay violación GPLv3 de código propio (LICENSE y SPDX
correctos), no hay fallo de compilación musl observado, no hay fallo de
arranque observado (no se ejecutó) y no hay exceso grave de RAM. Los nits,
incluido MED-1, se encolan para el builder sin frenar el merge a
`integration`.

**Revisor:** `Agent-Role: reviewer` · `Agent-Model: hy4` · `Review-Status: APPROVED-WITH-NITS`
