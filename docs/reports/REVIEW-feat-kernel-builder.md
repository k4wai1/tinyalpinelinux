<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/kernel-builder` (Sprint 1, Dominio A)

- **Rama:** `feat/kernel-builder` (base `main` @ `b0d43fd`)
- **Commits auditados:** `df1cabf`, `08d459e`, `6008aef`, `11f977f`
- **Revisor:** `Agent-Role: reviewer`, `Agent-Model: hy4`
- **Fecha:** 2026-12-12
- **Veredicto:** **APPROVED-WITH-NITS**

---

## 1. Alcance y método

Se auditó el diff completo `main..HEAD` (4 archivos nuevos, 1435 líneas
añadidas), se reideron los 4 trailers de commit, se ejecutaron validaciones
estáticas (`bash -n`, `build.sh --check`) y pruebas negativas reproducibles en
`/tmp/opencode` (sin escribir en el repositorio), y se contrastaron las
afirmaciones del informe con fuentes externas (kernel.org, Kconfig de v6.18).

No se modificó código ni informes del builder. Única escritura: este archivo.

---

## 2. Checklist de auditoría

| # | Comprobación | Resultado | Evidencia |
|---|---|---|---|
| 1 | SPDX `GPL-3.0-or-later` en todo archivo nuevo | ✅ | `kernel/build.sh:2`, `kernel/make-usb.sh:2`, `kernel/configs/tinyalpine.config:1`, `docs/reports/REPORT-003-kernel-build.md:1` |
| 2 | Dependencias compatibles con GPLv2 | ✅ | `kernel/build.sh:6-9` (tarball Linux GPLv2 desde kernel.org), `kernel/build.sh:239-240` (solo toolchain FLOSS: gcc/make/bc/flex/bison/zstd/cpio). Sin blobs ni dependencias propietarias. |
| 3 | Sin bloatware (glibc/systemd/GTK/Qt/Electron) | ✅ | `kernel/configs/tinyalpine.config:209-218` (`# SOUND`, `# KVM`, `# XEN`, `# HYPERV`, `# MD`, `# BLK_DEV_DM`, `# DRM_AMDGPU`, `# DRM_NOUVEAU`, `# HIBERNATION`, `# SUSPEND`); `grep -iE 'glibc\|systemd\|gtk\|qt\|electron'` sobre el fragmento → 0 coincidencias. El kernel no enlaza glibc ni incluye runtimes de usuario. |
| 4 | `-Os`, sin instrumentación de depuración | ✅ | `kernel/configs/tinyalpine.config:32-45` (`CC_OPTIMIZE_FOR_SIZE=y`, `# PERFORMANCE`, `# DEBUG_KERNEL`, `# DEBUG_INFO*`, `# FTRACE`, `# KPROBES`, `# KALLSYMS_ALL`, `# DEBUG_FS`) |
| 5 | ZRAM con zstd desde arranque temprano | ✅ | `kernel/configs/tinyalpine.config:78-90`: `ZRAM=y`, `ZSMALLOC=y`, `ZRAM_BACKEND_ZSTD=y`, solo backend zstd (81-85), `ZRAM_DEF_COMP="zstd"` (86), `# TRANSPARENT_HUGEPAGE` (90) |
| 6 |_root volátil / extensiones RO sin extracción en `/` | ✅ | `kernel/configs/tinyalpine.config:99-112` (`TMPFS`, `DEVTMPFS`, `SQUASHFS`+`SQUASHFS_ZSTD`, `OVERLAY_FS`, `BLK_DEV_LOOP`). El fragmento no habilita ningún mecanismo de descompresión de `.apk` en `/`; las extensiones se montan vía loop+overlay. `TMPFS=y` es obligatorio para el root volátil de AGENTS §1.3, no para extensiones. |
| 7 | Compresión zstd de kernel/initrd/módulos | ✅ | `kernel/configs/tinyalpine.config:50-70` (`KERNEL_ZSTD`, `RD_ZSTD`, `INITRAMFS_COMPRESSION_ZSTD`, resto desactivado), `198-203` (`MODULE_COMPRESS_ZSTD`, `MODULE_COMPRESS_ALL`) |
| 8 | IKCONFIG / auditoría | ✅ | `kernel/configs/tinyalpine.config:26-27`; `kernel/build.sh:317-318` (aserciones) |
| 9 | ≥2 GB host: el build no instala nada | ✅ | `kernel/build.sh:231-243` (`exit 3`), `kernel/build.sh:486-498` (guard de toolchain antes de compilar). Reproducido: `FULL_EXIT=3`. |
| 10 | Presupuesto ≤130 MB / métricas honestas | ✅ | `docs/reports/REPORT-003-kernel-build.md:288-302` (§7.2 rotulado "**no medidas**") y `:341-351` (§9.1 "objetivo ≤130 MB"). El script imprime valores reales en `metrics.txt` (`kernel/build.sh:397-438`). |
| 11 | NIT-1 corregido (`CC_OPTIMIZE_FOR_SIZE`) | ✅ | `kernel/configs/tinyalpine.config:32-33`; reporte en `docs/reports/REPORT-003-kernel-build.md:177` |
| 12 | NIT-2 corregido (`CONFIG_ZRAM_DEF_COMP="zstd"` como cadena, sin símbolo de elección) | ✅ | `kernel/configs/tinyalpine.config:86`; `grep -rn ZRAM_DEF_COMP_ZSTD kernel/ docs/...` → 0. Verificado contra `drivers/block/zram/Kconfig` de v6.18 (`config ZRAM_DEF_COMP` → `default "zstd" if ZRAM_DEF_COMP_ZSTD`; el fragmento deja zstd como único backend visible). Razonamiento en `docs/reports/REPORT-003-kernel-build.md:180-198`. |
| 13 | Versión/hash anclados y veraces | ✅ | `kernel/build.sh:47-48` (`6.18.67`, `5101aecb...a54c`). Verificado en vivo contra https://www.kernel.org/releases.json (6.18.67 = longterm, 2026-12-06) y `sha256sums.asc` (línea exacta coincidente). Reporte: `:24-30`, `:442-451`. |
| 14 | Descarga/verificación fail-closed | ✅ | `kernel/build.sh:257-289`. Reproducido con mirror `file://`: correcto → `DOWNLOAD_EXIT=0`; digest erróneo → `BAD_SHA_EXIT=1`. |
| 15 | `make-usb.sh` fail-closed, sin escritura sin confirmación | ✅ | `kernel/make-usb.sh:82-88` (firma ISO), `:90-112` (block device / partición / virtual), `:117-135` (ro + montado), `:140-166` (disco del sistema + swap), `:171-181` (capacidad), `:201-215` (`--dry-run` y confirmación tipada), `:221-239` (`dd`+`sync`+`--verify`). Confirmación requerida salvo `--yes` (documentado como peligroso, `:26`); `--dry-run` sale antes de root y de `dd` (`:201-206`). |
| 16 | Pruebas negativas USB reproducidas | ✅ | `--device` ausente → 2; fichero regular → 4; `/dev/null` → 4; ISO sin `CD001` → 4; `--dry-run` sobre destino inválido → 4. Coincide con `docs/reports/REPORT-003-kernel-build.md:258-270`. |
| 17 | Sin binarios >1 MB / secretos / archivos scratch | ✅ | `git diff --name-only main..HEAD` = solo 4 archivos de texto; `find` (excluyendo `.git`) → 0 ficheros >1 MB; búsqueda de `password\|token\|api_key\|private_key\|BEGIN ... PRIVATE KEY\|AKIA\|ghp_` → 0 coincidencias; sin `*.tmp/part/bak/log/iso/tar` versionados. Todo el output va a `TINYALPINE_SCRATCH` (`kernel/build.sh:53`, `docs/reports/REPORT-003-kernel-build.md:88-90`). |
| 18 | Rutas dentro del dominio | ✅ | `kernel/build.sh`, `kernel/make-usb.sh`, `kernel/configs/tinyalpine.config`, `docs/reports/REPORT-003-kernel-build.md`. Nada fuera de `kernel/` + su reporte. Sin push/checkout/merge por parte del revisor. |
| 19 | Trailers builder/deepseek/PENDING en los 4 commits | ✅ | `git log --format=full main..HEAD`: los 4 llevan `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING`. |
| 20 | Limitaciones del informe son ciertas | ✅ | `flex`/`bison`/`qemu-system-x86_64`/`depmod` ausentes confirmados por `build.sh --check` (salida reproducida) y `command -v`. `docs/reports/REPORT-003-kernel-build.md:369-382` (§10) no afirma compilación ni arranque reales; `:10`, `:21-22`, `:276-286` marcan "No ejecutado". |
| 21 | Compilación musl / arranque QEMU | N/A | Esta rama es Dominio A (kernel), sin Rust/musl. No hay código musl nuevo que compilar. El arranque QEMU no se ejecutó y no hay evidencia de fallo; la config habilita `VIRTIO_BLK`/`VIRTIO_PCI`/`VIRTIO_CONSOLE` builtin (`kernel/configs/tinyalpine.config:154-158`), `EFI_STUB` (`:172`) y consola serie (`:177-178`), coherente con el comando de `kernel/build.sh:466-479`. |

---

## 3. Hallazgos por severidad

### Bloqueantes (BLOCKED)
**Ninguno.** No hay violación GPLv2, fallo de compilación musl, fallo de arranque
QEMU demostrado ni exceso grave de RAM.

### Menores (NIT — no frenan el merge)

- **NIT-R1 — Fecha del informe un día en el futuro.**
  `docs/reports/REPORT-003-kernel-build.md:8` y `:30` usan `2026-12-13`, mientras
  la fecha de la auditoría es `2026-12-12`. Corregir a `2026-12-12` o aclarar
  zona horaria. Impacto: documental, cero funcional.

- **NIT-R2 — Múltiples descompresores SquashFS habilitados.**
  `kernel/configs/tinyalpine.config:106-109` activa `SQUASHFS_ZSTD/XZ/LZ4/ZLIB`
  cuando el modelo TinyAlpine usa zstd (`:50`, `:59`, `:80`). Recortar a `ZSTD`
  ahorraría unos cientos de KB de kernel. Dentro del presupuesto de 130 MB;
  no bloquea.

- **NIT-R3 — `make-usb.sh` no valida que la ISO sea realmente híbrida.**
  `kernel/make-usb.sh:82-88` solo comprueba la firma ISO9660 `CD001` en `0x8001`;
  no verifica El Torito ni la imagen de arranque EFI que el propio script
  describe como requisito (`:6-9`). Una ISO no híbrida pasaría los checks y
  grabaría un dispositivo que no arranca. Es una limitación funcional (no de
  seguridad destructiva) y el informe ya indica que la ISO la produce
  `iso-builder` (Dominio E). Sugerencia: añadir `--check-hybrid` o documento
  de responsabilidad del productor de la ISO.

- **NIT-R4 — Resolución real de `ZRAM_DEF_COMP` pendiente de CI.**
  `kernel/build.sh:312-346` comprueba la cadena `"zstd"` después de
  `olddefconfig`, pero esa cadena es un símbolo oculto recalculado a partir de
  una *choice*; sin `flex`/`bison` no se pudo ejecutar `merge_config.sh` ni
  `olddefconfig`. La lógica coincide con `drivers/block/zram/Kconfig` de v6.18,
  pero debe confirmarse en un host con toolchain. Ya está declarado en
  `docs/reports/REPORT-003-kernel-build.md:379-382`.

- **NIT-R5 — `modules.dep` no generado en este host.**
  `depmod` ausente (`docs/reports/REPORT-003-kernel-build.md:54`, `:363`).
  `modules_install` copia los `.ko.zst` pero no crea dependencias; mitigado en
  el sistema destino/CI con `depmod -a`. Informativo.

- **NIT-R6 — Códigos de salida del check de montajes.**
  En `kernel/make-usb.sh:125-131`, si `lsblk` falla, la asignación bajo
  `set -e` termina con código 1 en lugar de `abort` (4). Sigue siendo
  fail-closed (no escribe); solo cambia el código. Informativo.

---

## 4. Veredicto

**APPROVED-WITH-NITS.** La rama cumple GPLv2 en los cuatro archivos nuevos, no
introduce bloatware ni dependencias incompatibles, mantiene el modelo RAM/SquashFS
coherente con ≤130 MB (con métricas no reales explícitamente marcadas como
esperadas), verifica versión y SHA-256 reales contra kernel.org, y su grabador USB
es fail-closed con protecciones de dispositivo y confirmación tipada
(reproducidas). Los trailers de los cuatro commits son correctos. Los seis NITs
son menores y no impiden el merge a `integration`; pueden encolarse como tareas
futuras.
