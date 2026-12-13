<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — research/tinycore-corepure64

- **Worktree auditado:** `/home/usb/tinyalpine-worktrees/research-tinycore-corepure64`
- **Rama:** `research/tinycore-corepure64`
- **Commits auditados:** `b7c33ef` (scripts de auditoría) y `032135c` (REPORT-001), sobre `main`
- **Revisor:** hy4 (subagente `reviewer`)
- **Fecha:** 2026-12-12
- **Veredicto:** `APPROVED-WITH-NITS`

---

## 1. Resumen

Se auditaron los 2 commits del builder (4 archivos nuevos, 721 líneas; `git diff --stat main..HEAD`). El trabajo es **de investigación**: entrega 3 scripts de auditoría reproducibles y un informe técnico; no modifica código de producción ni del kernel compilado.

La verificación se hizo contrastando cada cifra del informe contra los artefactos reales descargados en `/tmp/opencode/tinycore-audit` (ISOs, `distribution_files`, configs publicados, rootfs y módulos extraídos). **Todas las cifras principales (bytes, MD5, firmas de compresión, conteos de ficheros/módulos, totales y diffs de símbolos del `.config`) coinciden exactamente.** No se encontraron violaciones GPLv2, bloatware, binarios grandes, secretos ni rutas fuera de `kernel/` y `docs/`.

Los trailers de ambos commits son correctos: `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING`.

Se encontraron **3 nits de precisión documental** y 2 observaciones informativas (sin QEMU, sin build musl en esta rama). Ninguno activa `BLOCKED` según la regla del proyecto (`AGENTS.md:49`).

---

## 2. Checklist de los 4 puntos críticos

### 2.1 GPLv2 — **PASS**

| Evidencia | Resultado |
|---|---|
| `kernel/audit-tinycore.sh:2`, `kernel/compare-kernel-configs.sh:2`, `kernel/extract-iso.py:2` | `SPDX-License-Identifier: GPL-3.0-or-later` presente en los 3 scripts nuevos. |
| `docs/reports/REPORT-001-tinycore-audit.md:1` | SPDX presente también en el informe; additionally declara licencia `GPL-3.0-or-later` en el encabezado. |
| `kernel/extract-iso.py:21` (`import pycdlib`) | Única dependencia externa. `pycdlib 1.23.0` del venv es **LGPL-2.1-only** (verificado en `venv/lib/python3.13/site-packages/pycdlib-1.23.0.dist-info/METADATA`): compatible con GPLv2 y, además, **solo de desarrollo** (auditoría; report:338-352 lo ejecuta en venv bajo `/tmp`). No se incluye en el sistema base ni se commitea. |
| `git -C … ls-tree -r -l HEAD` | No hay binarios ni payloads commiteados; el blob más grande es el propio informe (24 323 B). |
|Diff completo | Sin secretos (`api_key`/`token`/`BEGIN PRIVATE KEY`/… = 0 coincidencias). |

### 2.2 Sin bloatware — **PASS**

| Evidencia | Resultado |
|---|---|
| `kernel/audit-tinycore.sh:1`, `kernel/compare-kernel-configs.sh:1` | `#!/usr/bin/env bash` + estándar POSIX/coreutils (`curl`, `md5sum`, `od`, `stat`, `grep`, `awk`, `cpio`, `comm`); ningún runtime pesado. |
| `kernel/extract-iso.py:17-24` | Python estándar + un solo módulo opcional (pycdlib, dev-only). Sin GTK/Qt/Electron/systemd. |
| `docs/reports/REPORT-001-tinycore-audit.md:107` | El informe declara explícitamente que el userland glibc de Tiny Core **no se reutiliza** en TinyAlpine; solo se toma el modelo de arranque. |
| `docs/reports/REPORT-001-tinycore-audit.md:302-323` | La propuesta de `.config` desactiva debug/ftrace/kprobes, sound, BT, WLAN, KVM/XEN/HYPERV, RAID/DM y DRM pesado (AMDGPU/Nouveau). Ninguna dependencia glibc/systemd en el sistema base propuesto. |
|Diff completo|No se añade código C/C++ ni paquetes; solo scripts y documentación. |

### 2.3 RAM / almacenamiento (130 MB) — **PASS**

| Evidencia | Resultado |
|---|---|
| `docs/reports/REPORT-001-tinycore-audit.md:292-293` | Kernel sin árbol completo de módulos embebido; initramfs mínimo (~2–3 MB); módulos como extensiones SquashFS bajo demanda. |
| `docs/reports/REPORT-001-tinycore-audit.md:279-284` | Modelo volátil: ZRAM zstd **antes** del userland; las extensiones **no se copian** a `/` (prohíbe `cp -ais` de Tiny Core); SquashFS + overlayfs solo lectura; persistencia explícita vía whitelist tipo `filetool.sh`. Cumple `AGENTS.md:11-12`. |
| `docs/reports/REPORT-001-tinycore-audit.md:306-310` | `CONFIG_ZRAM=y`, `CONFIG_ZRAM_BACKEND_ZSTD=y`, `CONFIG_ZRAM_DEF_COMP="zstd"`, `CONFIG_ZRAM_WRITEBACK=y`; zstd también en payload e initramfs (`:303-304`). |
| `docs/reports/REPORT-001-tinycore-audit.md:308` | `CONFIG_SQUASHFS=y` + `CONFIG_SQUASHFS_ZSTD=y` + `CONFIG_OVERLAY_FS=y` + `CONFIG_BLK_DEV_LOOP=y`: montaje loop/SquashFS, sin descompresión en tmpfs. |
| `docs/reports/REPORT-001-tinycore-audit.md:322-334` | Presupuesto estimado en reposo **≤130 MB** con desglose y alerta explícita de no embeber `modules64.gz` (13–15 MB). Coherente con `AGENTS.md:10`. |
|No se propone| Ninguna línea del diff sugiere descomprimir `.apk`/extensiones en tmpfs ni usar lz4/gzip en el diseño propio. |

### 2.4 Veracidad técnica de REPORT-001 — **PASS (con nits)**

Contraste realizado contra `/tmp/opencode/tinycore-audit` (existe; con ISOs y payloads reales):

| Afirmación del informe | Evidencia de verificación | Resultado |
|---|---|---|
| ISOs 24 434 688 / 26 294 272 B; Δ +1 859 584 (+7,610 %) | `report:59`; `stat` sobre `CorePure64-16.2.iso` y `CorePure64-17.1.iso` | ✅ idéntico |
| `vmlinuz64` 7 160 320 / 7 496 192; `modules64.gz` 13 205 442 / 14 713 279; `rootfs64.gz` 3 668 877 / 3 720 511; `corepure64.gz` 16 854 643 / 18 378 734 | `report:60-63`; `stat series{16,17}/dist/*` e `iso/boot/corepure64.gz` | ✅ idéntico |
| MD5 de ISOs y payloads | `report:40-43`; `md5sum` de los 8 artefactos | ✅ los 8 coinciden |
| Compresión gzip (`1f 8b 08`) en `modules64.gz`, `rootfs64.gz`, `corepure64.gz`; bzImage con payload gzip; syssize `0x6cf20`→`0x72120` | `report:79-86`; `od -An -tx1 -N6` y `file` | ✅ idéntico; sin xz/zstd |
| Rootfs 196 ficheros / 68 dirs, 9 432 611 → 9 594 398 B; único diff de inventario `libstdc++.so.6.0.33→.34` | `report:95-107`; `find`/`du -sb` y `diff rf16.list rf17.list` | ✅ idéntico |
| Módulos: 899→920 ficheros, 897→915 `*.ko.gz`, 13 683 830→15 538 201 B; mayores `mlx5_core` 662 135, `ice` 392 190, … | `report:115-123`; `find`/`du -sb` | ✅ idéntico |
| Totales `.config`: 2335/2760/2061/5257 y 2399/2773/2159/5334; diffs +126/−62 `=y`, +60/−47 `=m` | `report:147-160`; `grep -c` sobre `config{16,17}.published` y `config-diff/*` | ✅ idéntico |
| `CONFIG_IKCONFIG` no embebido | `report:133-139`; `grep -abo IKCFG_ST` = 0 en ambos `vmlinuz64`; `./extract-ikconfig` → `Cannot find kernel config.` (exit 1); `# CONFIG_IKCONFIG is not set` en ambos configs publicados | ✅ idéntico |
| Ciclo de arranque `init → busybox init → rcS → tc-config → tce-setup → tce-load → tc-restore/filetool.sh`; ZRAM `MemFree/4`+mkswap+swapon; SquashFS loop + `cp -ais` | `report:208-285`; lectura de `series17/rootfs/init`, `etc/inittab`, `etc/init.d/rcS`, `tc-config:131-138,561,626`, `tce-setup:72,83,166`, `tce-load:138-143`, `filetool.sh:184-273` | ✅ idéntico |
| Tamaños de scripts clave (init 492, tc-config 18 497, tce-load 8 402, tce-setup 4 674, filetool.sh 9 676, tc-restore.sh 1 416, tc-functions 7 446→8 215) | `report:105`; `stat` sobre ambos rootfs extraídos | ✅ idéntico |
| Sin QEMU para medir latencia | `report:363`; `command -v qemu-system-x86_64` y `qemu-system-x86` → no encontrados; `/dev/kvm` presente | ✅ afirmación honesta y verificable |

**Excepciones menores** (ver §3): `report:185`, `report:27` y `report:125`. Ninguna invalida las cifras verificadas ni el diseño propuesto.

---

## 3. Hallazgos por severidad

### Baja (NIT-1) — inaccuracy en tabla de `.config`: optimización del compilador
`docs/reports/REPORT-001-tinycore-audit.md:185` afirma `CONFIG_CC_OPTIMIZE_FOR_*` = `(perf)` en v16 y v17 con recomendación «cambiar a `_SIZE`». Los configs publicados tienen **`CONFIG_CC_OPTIMIZE_FOR_SIZE=y`** en ambos (`/tmp/opencode/tinycore-audit/config16.published:229`, `config17.published:235`; y `# CONFIG_CC_OPTIMIZE_FOR_PERFORMANCE is not set`). La recomendación de `report:295,302` ya es correcta; hay que corregir solo la tabla. No afecta al diseño ni a RAM.

### Baja (NIT-2) — símbolo de kernel inexistente en el resumen
`docs/reports/REPORT-001-tinycore-audit.md:27` cita `CONFIG_ZRAM_DEF_COMP_ZSTD`, que **no existe** como símbolo de kernel. La forma correcta es `CONFIG_ZRAM_DEF_COMP="zstd"` (ya usada correctamente en `report:306`, junto con `CONFIG_ZRAM_BACKEND_ZSTD=y`). Sugerir alinear el resumen con §8.2.

### Baja (NIT-3) — detalle de inventario de módulos
`docs/reports/REPORT-001-tinycore-audit.md:125` enumera `net/ethernet/intel/libie (+2)` con base implícita 0→2; el artefacto real contiene `libie.ko.gz` en v16 y `libie.ko.gz` + `libie_fwlog.ko.gz` + `libie_adminq.ko.gz` en v17, es decir **1→3** (el delta +2 sí es correcto). El resto de conteos de la línea (hid 120→121, platform/x86 58→51, net/phy 52→51, net/usb 37→37, mmc/host 21→22, crypto 12→15 — este último en `kernel/crypto`—, pinctrl/intel 18→18) fue verificado y coincide.

### Informativa (INFO-1) — sin medición de arranque en QEMU
Declarado en `report:363` y confirmado: no hay `qemu-system-x86_64`/`qemu-system-x86` en el entorno. No es `BLOCKED`: no hubo fallo de arranque, sino ausencia de herramienta de medida; la latencia se trata como hipótesis con proxies medibles (`report:197-204`). Queda como tarea pendiente para el Sprint 1.

### Informativa (INFO-2) — sin build musl ni compilación de kernel en esta rama
El branch es `research/*` y entrega solo scripts e informe; no hay código Rust/musl ni `.config` compilada. Por tanto no hay «fallo de compilación musl» que auditar aquí. La propuesta de `.config` (`report:286-334`) se declara explícitamente como opciones a validar en CI (`report:368`), lo cual es honesto.`AGENTS.md:49` no considera esta ausencia motivo de bloqueo.

### Informativa (INFO-3) — redacción de `corepure64.gz`
`report:71` lo describe como «concatenación empaquetada de rootfs64.gz + modules64.gz». El artefacto verificado es un **único cpio.gz** que contiene el contenido sin comprimir de rootfs y módulos (`gzip -dc … | cpio -it` → `run/…`, `etc/…`, `lib/modules/…`, `usr/local/lib/modules/…`). El cálculo de tamaño y la conclusión son correctos; solo conviene precisar el formato.

---

## 4. Integridad del cambio

| Comprobación | Resultado |
|---|---|
| `git diff --stat main..HEAD` | 4 archivos, 721 inserciones, 0 borrados; solo `kernel/` y `docs/reports/`. ✅ |
| `git ls-tree -r -l HEAD` | Sin binarios grandes (máx. 24 323 B, el informe). ✅ |
| Secretos / credenciales | 0 coincidencias en el diff. ✅ |
| Archivos scratch en el repo | 0; todos los payloads quedan en `/tmp/opencode/tinycore-audit` (`kernel/audit-tinycore.sh:26,87`). ✅ |
| Trailers `b7c33ef` y `032135c` | `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING` en ambos. ✅ |
| Estado del worktree | Limpio; sin checkout/switch/merge/push por parte del revisor. ✅ |

---

## 5. Veredicto

**`APPROVED-WITH-NITS`**

Justificación: no se dan las condiciones de `BLOCKED` definidas en `AGENTS.md:49` — no hay violación GPLv2 (SPDX en todo archivo nuevo; pycdlib LGPL-2.1-only y dev-only), no hay fallo de compilación musl (no hay código musl en esta rama), no hay fallo de arranque en QEMU (no se ejecutó; limitación declarada) y no hay exceso grave de RAM (la propuesta apunta a ≤130 MB con SquashFS/ZRAM/zstd y sin módulos embebidos). Los tres nits son correcciones documentales menores; el informe es técnicamente veraz en todas sus cifras estructurales y los scripts son reproducibles y verificados por MD5.

Recomendación para el builder: aplicar NIT-1, NIT-2 y NIT-3 en el informe antes del merge final (no requiere reauditoría completa).

---

Agent-Role: reviewer
Agent-Model: hy4
Review-Status: APPROVED-WITH-NITS
