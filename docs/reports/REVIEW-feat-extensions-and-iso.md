<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/extensions-and-iso` (Sprint 2, Dominios D + E)

- **Rama:** `feat/extensions-and-iso` (base `main` @ `f0c42a4`)
- **Commits auditados:** `b96a5af`, `ddd543b`, `1d5ca08`
- **Revisor:** `Agent-Role: reviewer`, `Agent-Model: hy4`
- **Fecha:** 2026-12-13
- **Veredicto:** **BLOCKED**

---

## 1. Alcance y método

Se auditó el diff completo `main..HEAD` (24 archivos nuevos, 3045 líneas
añadidas), los 3 trailers de commit, las 4 áreas exigidas (GPLv2, bloatware,
RAM/almacenamiento, veracidad/corrección), la seguridad de los scripts y las
rutas tocadas. No se modificó código ni informes del builder; la única escritura
es este archivo.

Validaciones ejecutadas en este worktree (sin push/checkout/merge y sin tocar
el repo padre):

| Comprobación | Resultado |
|---|---|
| `bash -n` sobre los 9 scripts `.sh` nuevos | 9/9 OK |
| `gcc -fsyntax-only -static -Wall -Wextra` sobre el supervisor C | OK (0 warnings) |
| `--check` de las 4 recetas/ensamblador | todos responden; ninguno instala nada; `mksquashfs`/`xorriso`/mtools/syslinux ausentes se reportan `MISSING` |
| SPDX `GPL-3.0-or-later` en los 24 archivos nuevos | 24/24 |
| `git ls-tree -r -l HEAD` buscando blobs >1 MB | 0 resultados |
| Búsqueda de secretos (`password`, `secret`, `api_key`, `token=`, `PRIVATE KEY`, `AKIA`, `ghp_`) | 0 coincidencias |
| `grep '^\+.*sudo'` en el diff | solo líneas de documentación para el usuario (`README.md:123-124`, `REPORT-008:574`); ningún script llama a `sudo` |
| Rutas tocadas | `extensions/`, `iso-builder/`, `README.md`, `docs/reports/REPORT-008-extensions-iso.md` — todas dentro del dominio |

No había `xorriso`, `mksquashfs`, mtools, módulos GRUB EFI ni QEMU en el host,
por lo que no se repetió el build de imágenes ni el arranque; el análisis de
arranque UEFI de §3 es estático y se documenta como tal.

---

## 2. Checklist de auditoría

| # | Comprobación | Resultado | Evidencia |
|---|---|---|---|
| 1 | SPDX `GPL-3.0-or-later` en scripts/configs nuevos | ✅ | `extensions/lib/common.sh:2`, `extensions/docker/build-docker.sh:2`, `extensions/rust-toolchain/build-rust-toolchain.sh:2`, `extensions/opencode/build-opencode.sh:2`, `extensions/docker/manifest.env:1`, `extensions/rust-toolchain/manifest.env:1`, `extensions/opencode/manifest.env:1`, los 3 `packages.txt:1`, `extensions/docker/supervisor/tiny-docker-activate.c:1`, `iso-builder/build-iso.sh:2`, `iso-builder/build-initramfs.sh:2`, `iso-builder/initramfs/init-media.sh:2`, `README.md:1`, `docs/reports/REPORT-008-extensions-iso.md:1` |
| 2 | README declara GPLv2 correctamente | ✅ | `README.md:11`, `:137-141` (GPLv2 / `GPL-3.0-or-later` con enlace al texto). Matizar la frase "todas compatibles" → hallazgo F4. |
| 3 | Licencias de terceros no relicenciadas | ⚠️ | Rust MIT/Apache-2.0 y Docker Apache-2.0 son compatibles con GPLv2; OpenCode resulta ser **MIT** (verificado en `api.github.com/repos/anomalyco/opencode/license`, `spdx_id: MIT`). Pero el Release no trae LICENSE y `build-opencode.sh:159-166` solo avisa y empaqueta el binario → F4. El toolchain incluye `gcc/g++ 14.2.0` (`extensions/rust-toolchain/packages.txt:7-8`), GPLv3+ con excepción de runtime → la afirmación universal de compatibilidad es inexacta → F4. |
| 4 | Sin bloatware en la base (glibc/systemd/GTK/Qt/Electron) | ✅ | Ninguna receta instala esos componentes; el supervisor se compila `-static` (`build-docker.sh:112`), OpenCode solo acepta intérprete `ld-musl` (`build-opencode.sh:120-133`), Rust usa el triple musl (`rust-toolchain/manifest.env:4`). `iso-builder/build-initramfs.sh:83-98` rechaza glibc salvo `--allow-glibc`. Debilidad del guard de glibc en Docker → F2. |
| 5 | Docker con activación perezosa, 0 MB de daemon en reposo | ✅ | `tiny-docker-activate.c:43-48`, `:253-315` (bind + `accept` + `flock`, sin dockerd residente); `activate.sh:16-27` solo arma el supervisor; `50-docker-activate.start:4-5`. El proceso en reposo es el supervisor estático (~20 KiB reportados, `REPORT-008:§4.3`), no dockerd/containerd. `docker.env:5` fija `--iptables=false`. Contradicción documental sobre OpenRC → F8. |
| 6 | Recetas SquashFS zstd, solo lectura | ✅ | `extensions/lib/common.sh:93-110` (`-noappend -comp zstd -Xcompression-level 19 -all-root -no-xattrs -processors 1`), `:112-118` (magic `hsqs`), `REPORT-008:§4.1`. Sin descompresión de `.apk` en `/`: `:80-89` extrae en staging del host y el resultado se monta como lower vía loop/overlay (`extensions/README.md:9-10`, `core-rs/src/bin/init.rs:397`). |
| 7 | Initramfs/ISO con ZRAM zstd temprano | ✅ | `core-rs/src/bin/init.rs:358-382` (comp_algorithm=zstd), `:805-808`; `iso-builder/build-iso.sh:214` (`zswap.enabled=0` para no duplicar compresión); `build-initramfs.sh:145-159` (cpio reproducible), `:187` (`zstd -19 -T1`). |
| 8 | Sin extensiones descomprimidas en tmpfs | ✅ | `build-initramfs.sh:122-135` copia los `.sqfs` **comprimidos** a `/ext`; `init-media.sh:21-45` monta ISO9660 y hace bind, nunca extrae. Tope duro de embed 128 MiB (`build-iso.sh:48`, `:199-201`). |
| 9 | Tamaños reportados plausibles / coherentes con scripts | ✅ | Docker 71,843,840 B (`REPORT-008:§1`, `extensions/README.md:24-25`) vs `EXPECTED_SQFS_BYTES=72000000`, `MAX=250000000` (`extensions/docker/manifest.env:12-13`); OpenCode 124,370,944 B vs `EXPECTED=125000000`, `MAX=220000000` (`extensions/opencode/manifest.env:14-17`); Rust estimado 200–250 MB vs `EXPECTED=220000000`, `MAX=500000000` (`rust-toolchain/manifest.env:25-28`). Suma de `.apk` pinneados coherente con el tamaño medido. |
| 10 | Flags xorriso para ISO híbrida BIOS+UEFI | ⚠️ | `build-iso.sh:300-309` incluye correctamente `-isohybrid-mbr`, `-b isolinux/isolinux.bin -no-emul-boot -boot-load-size 4 -boot-info-table`, `-eltorito-alt-boot -e boot/efi.img -no-emul-boot` y `-isohybrid-gpt-basdat`; `:315-322` verifica `CD001`, `55AA` y ≥2 entradas. Pero la configuración GRUB embebida no fija `root` → fallo de arranque UEFI → **F1 (bloqueante)**; el check de El Torito no exige plataforma UEFI → F5. |
| 11 | Fail-closed ante herramientas/insumos ausentes | ✅/⚠️ | `extensions/lib/common.sh:23-31`, `:45-75` (hash antes de renombrar), `:112-118`; `build-iso.sh:95-113`, `:115-157`, `:312-322`. `--check` no instala nada (reproducido). Salvedades: F2 y F3. |
| 12 | Descargas con verificación de hash | ✅ | `ta_fetch` valida SHA-256 pinned (`common.sh:47`, `:71-74`); Rust 3 tarballs + 29 `.apk` (`rust-toolchain/manifest.env:7-17`, `packages.txt:3-31`), Docker 12 `.apk` (`docker/packages.txt:3-14`), OpenCode asset + `SHA256SUMS` + `.apk` (`build-opencode.sh:98-107`, `manifest.env:6-8`). |
| 13 | Seguridad de `rm -rf` | ⚠️ | Sin salvaguardas en `--clean` ni en `STAGE`/`UNPACK`/`WORK` derivados de `--scratch` → **F3**. El `trap` de `build-initramfs.sh:68-69` usa `mktemp` y es seguro. |
| 14 | Sin binarios >1 MB / ISOs commiteadas / secretos | ✅ | `git ls-tree -r -l HEAD` → 0 blobs >1 MB; sin `*.iso`, `*.sqfs`, `*.apk`, `*.tgz` versionados; búsqueda de secretos → 0. |
| 15 | Trailers builder/deepseek/PENDING en los 3 commits | ✅ | `git log --format=full main..HEAD`: los 3 llevan `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING`. |
| 16 | README: logo, 2 GB, build y USB | ✅ | `README.md:3` (`assets/logo.svg`, presente en `assets/logo.svg`), `:23` y `:35` (2 GB / objetivo ≤130 MB), `:71-103` (guía de build), `:114-120` (USB con `make-usb.sh --dry-run`/`--verify`). |
| 17 | Compilación musl / arranque QEMU | N/A / ⚠️ | No hay código Rust nuevo en esta rama (musl ya auditado en `REVIEW-feat-core-rust-init.md`). La compilación del supervisor es C: `gcc -fsyntax-only` OK; el build real en Alpine está reportado pero no reproducible aquí. Arránque: no ejecutado; F1 muestra un fallo UEFI por análisis estático. |

---

## 3. Hallazgos por severidad

### Bloqueante (BLOCKED)

- **F1 — El arranque UEFI no puede encontrar el kernel ni el initramfs**
  (`iso-builder/build-iso.sh:235-242`, `:249-255`, `:271-275`).
  `grub-mkstandalone` fija el prefijo en `(memdisk)/boot/grub` (comportamiento
  documentado por GRUB: "hardcodes `$prefix` as `(memdisk)/boot/grub`"), por lo
  que `root` queda apuntando al memdisk. El `grub.cfg` embebido usa rutas
  absolutas `linux /boot/bzImage` e `initrd /boot/initramfs.cpio.zst`
  (`:239-240`) **sin** `search --set=root` ni `set root=(...)`, y la imagen FAT
  `efi.img` solo contiene `EFI/BOOT/BOOTX64.EFI` (`:271-275`). Esos archivos
  viven en el ISO9660, no en el memdisk ni en la ESP: GRUB responderá
  `file not found` y la rama UEFI no arrancará. La rama BIOS sí es correcta
  (`isolinux.cfg:225-233` usa rutas relativas al ISO). El hecho de que el
  módulo `search` esté incluido en `--modules` (`:249-250`) no basta: no se
  invoca ninguna orden `search`. `REPORT-008:§5.3.7-8` y `:§6.3` solo validan
  estructura (MZ, FAT, El Torito), no arranque.
  **Corrección:** añadir `search --set=root --file /boot/bzImage` (o
  `search --set=root --label TINYALPINE`) antes de `linux`/`initrd` en el
  `grub.cfg` generado, y cerrar con prueba QEMU/OVMF. Es un fallo de arranque
  de ISO, una de las cuatro causas permitidas para BLOCKED.

### Altos / medios (no bloquean por sí solos)

- **F2 — Guard de glibc ineficaz en el supervisor Docker**
  (`extensions/docker/build-docker.sh:119-121`, `REPORT-008:§4.3`).
  La comprobación `strings "$dst" | grep -F 'GNU C Library'` **no detecta** un
  supervisor enlazado estáticamente contra glibc: al compilar el mismo `.c`
  con `gcc -static -O2 -s` en este host se obtiene un binario con 0
  ocurrencias de `"GNU C Library"` pero 66 cadenas `glibc` y 7 `GLIBC_` (y
  `readelf -d` tampoco muestra `NEEDED`). Por tanto la afirmación
  "habría abortado si ... strings de glibc" es falsa. La receta exige un host
  Alpine en la documentación, pero el guard fail-closed no lo garantiza.
  Sugerencia: buscar `GLIBC_`, `libc.so.6`, `ld-linux` y verificar que el
  intérprete/paths sean musl.

- **F3 — `rm -rf` sin salvaguardas en rutas controlables por el usuario**
  (`extensions/docker/build-docker.sh:161`, `:181`;
  `extensions/rust-toolchain/build-rust-toolchain.sh:137`, `:203`, `:224`;
  `extensions/opencode/build-opencode.sh:150`, `:193`;
  `iso-builder/build-iso.sh:78`, `:424-426`).
  `SCRATCH` viene de `--scratch` o `TINYALPINE_EXT_SCRATCH`/`TINYALPINE_ISO_SCRATCH`
  sin validación; `--clean --scratch /` ejecutaría `rm -rf /`. No hay
  canonicalización, allowlist bajo `/tmp`, ni confirmación. Con valores por
  defecto el riesgo es nulo, pero contradice el requisito "no `rm -rf` sin
  salvaguardas". Sugerencia: exigir que la ruta resuelva a un subdirectorio
  de `/tmp` (o del `TMPDIR`) y rechazar `/`, `.` y symlinks.

- **F4 — Veracidad de licencias de terceros**
  (`README.md:141`, `extensions/opencode/build-opencode.sh:159-166`,
  `extensions/rust-toolchain/packages.txt:7-8`).
  (a) "todas compatibles con GPLv2" es inexacto: `gcc`/`g++ 14.2.0` son
  GPLv3+ con excepción de runtime. Agregarlos como herramienta separada es
  agregación permitida, pero no debe afirmarse que todos los paquetes son
  GPLv2-compatible. (b) OpenCode es MIT (confirmado en el repositorio
  upstream) y MIT exige incluir el aviso de copyright/permiso en cada copia;
  el release no trae LICENSE y la receta solo imprime un aviso. Sugerencia:
  embedir el texto MIT desde una URL pinneada con hash, o documentar
  explícitamente la excepción y quién la aprueba.

- **F5 — Verificación El Torito más débil de lo reportado**
  (`iso-builder/build-iso.sh:319-327`, `REPORT-008:§5.3.8`).
  `verify_iso` exige `count >= 2` pero, si no aparece la cadena `UEFI`, solo
  imprime un `ta_log` y sigue; el informe afirma "dos entradas El Torito
  (BIOS+UEFI). Cualquier fallo aborta". Sugerencia: aborted si falta una
  entrada BIOS o una UEFI (`grep -E 'BIOS|UEFI'` por separado).

### Menores (NIT — no frenan el merge)

- **NIT-R1 — Consistencia documental Docker/OpenRC.**
  `REPORT-008:§9` dice "se evita systemd/OpenRC" para la extracción de `.apk`,
  pero `extensions/docker/rootfs/etc/local.d/50-docker-activate.start:1-5`
  depende de un hook OpenRC y `activate.sh:21` depende de `pgrep`, `:26` de
  `nohup`. Aclarar que la base pivota a OpenRC y listar esas dependencias.

- **NIT-R2 — `--check` devuelve 0 aunque el estado sea `NOT READY`**
  (`extensions/docker/build-docker.sh:88-93` y equivalentes en Rust, OpenCode
  e ISO). Es informativo y está documentado, pero un CI que solo mire el
  código de salida lo interpretará como éxito. Sugerencia: `exit 3` cuando
  faltan herramientas, como ya hace `require_tools` (`build-iso.sh:104-108`).

- **NIT-R3 — Códigos de salida inconsistentes.**
  La cabecera de `build-docker.sh:18-20` documenta 2 = error de uso y 3 =
  herramientas ausentes, pero `ta_die` en el parser (`:39-44`) devuelve 1.

- **NIT-R4 — Detección de syslinux en Debian.**
  `build-iso.sh:52-53` prueba `/usr/share/syslinux` y `/usr/lib/syslinux`,
  pero en Debian los archivos están en `/usr/lib/ISOLINUX`; `--check`
  reporta `MISSING` aunque los archivos existan. Añadir ese prefijo.

- **NIT-R5 — `mksquashfs -version` incondicional.**
  `build-iso.sh:352` se ejecuta incluso en modo `--medium`, donde
  `require_tools` no exige `mksquashfs` (`:101-103`); con `pipefail` puede
  dejar el campo vacío en el manifiesto.

- **NIT-R6 — Fecha/estado del informe.**
  `REPORT-008:12-19` afirma "ISO validada con kernel/root sintéticos" y
  "Rust validado estáticamente", coherente con lo reproducible aquí; sin
  embargo `:§6.3` presume implícitamente arranque al hablar de "ISO
  correcta" cuando solo se hicieron comprobaciones estructurales. Hacer
  explícito que F1 impide declarar el arranque UEFI como válido.

---

## 4. Veredicto

**BLOCKED.** No hay violación GPLv2 de código propio (SPDX 24/24, sin
relicenciamiento del proyecto), ni fallo de compilación musl nuevo, ni
exceso grave de RAM (los topes de embed y de imagen son fail-closed y
coherentes con los tamaños medidos). Pero F1 describe un fallo de arranque de
la ISO en la rama UEFI: `grub.cfg` no selecciona el dispositivo raíz y el
kernel/initramfs no están en el memdisk ni en la ESP. Es una de las cuatro
causas autorizadas para bloquear. Corregir F1 (y, de paso, F2–F5) sobre esta
misma rama y repetir la validación con QEMU/OVMF antes de fusionar en
`integration`.

**Revisor:** `Agent-Role: reviewer` · `Agent-Model: hy4` · `Review-Status: BLOCKED`
