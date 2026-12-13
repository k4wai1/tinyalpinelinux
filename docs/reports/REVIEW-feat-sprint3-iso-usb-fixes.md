# REVIEW — feat/sprint3-iso-usb-fixes (Sprint 3)

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

| Campo | Valor |
|---|---|
| Rama | `feat/sprint3-iso-usb-fixes` |
| Base | `main` @ `e832c3b` |
| HEAD revisado | `093889f` |
| Commits | `6bfa412`, `703183a`, `48942ce`, `093889f` |
| Agente | reviewer (hy4) |
| Fecha | 2026-12-13 |
| Veredicto | **APPROVED-WITH-NITS** |

## 0. Alcance y método

Se auditaron los 4 commits del rango `main..HEAD` (15 ficheros, +1039/−110) y se
reprodujeron las comprobaciones de forma independiente: ejecución de la batería
de tests, inspección del código fuente, y **generación de una ISO híbrida real
con `xorriso` dentro de `alpine:3.22`** (imagen ya presente; sin descargas
grandes, sin instalar nada en el host) para validar el catálogo El Torito
contra la especificación en lugar de aceptar afirmaciones del builder.

No se modificó código, scripts ni informes del builder. Única escritura: este
fichero.

## 1. Checklist con evidencia

| # | Comprobación | Evidencia | Resultado |
|---|---|---|---|
| 1 | SPDX `GPL-3.0-or-later` en todo fichero nuevo | 10 scripts nuevos + reporte: p. ej. `kernel/lib/iso-check.sh:2`, `iso-builder/lib/volume-id.sh:2`, `iso-builder/tests/test-el-torito.sh:2`, `docs/reports/REPORT-010...:3` | ✅ |
| 2 | Sin binarios >1 MB / ISOs / `.sqfs` / `.img` commiteadas | `find <wt> -size +1M` → vacío; `git diff --name-only` solo `.md`/`.sh` | ✅ |
| 3 | Rutas restringidas a `kernel/`, `iso-builder/`, `docs/reports/REPORT-010` | `git diff --name-status main..HEAD` (15 ficheros, todos dentro) | ✅ |
| 4 | Sin secretos en el diff | `git diff main..HEAD \| grep -iE '(password\|secret\|api[_-]?key\|token\|PRIVATE KEY\|AKIA…)'` → vacío | ✅ |
| 5 | Trailers de commit | Los 4 commits: `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING` | ✅ |
| 6 | `bash -n` limpio en los 17 scripts de `kernel/`+`iso-builder/` | `iso-builder/tests/test-static.sh:31-46`; recuento real `find … -name '*.sh' \| wc -l` = 17 | ✅ |
| 7 | Batería de tests ejecutada por el revisor | `iso-builder/tests/run-tests.sh --with-qemu` → `3 suites passed, 1 skipped, 0 failed`, rc=0 | ✅ |
| 8 | Números de REPORT-010 (49/0/1 skip) | 13 (`test-el-torito`) + 22 (`test-volume-id`) + 11 (`test-static`) + 3 (`test-boot-qemu` estáticos) = **49 comprobaciones, 0 fallos, 1 skip** | ✅ |
| 9 | H-1: solo `0x88` es arrancable; `0x91` cabecera; `0x98` no existe | `kernel/lib/iso-check.sh:24-28`, `:53-55`, `:109-129`; tests `:43-46` | ✅ (ver §2) |
| 10 | H-1: exige BIOS **y** EFI + MBR `55AA` + checksum | `kernel/lib/iso-check.sh:61-71`, `:85-87`, `:120-123`, `:137-140` | ✅ |
| 11 | El Torito validado contra ISO real de `xorriso` | Volcado reproducido abajo (§2); validador `rc=0`, variante sin MBR `rc=1` | ✅ |
| 12 | `--volume-id`: sin inyección en ruta ni GRUB | `iso-builder/lib/volume-id.sh:16-48`, `iso-builder/lib/boot-config.sh:27-45`, `iso-builder/build-iso.sh:97-99,108,240` | ✅ (nit N1) |
| 13 | Contrato `ta_require` rc=3 unificado en el ámbito | `iso-builder/lib/contract.sh:12-21`; importado en `build-iso.sh:35` y `build-initramfs.sh:29` | ✅ (nit N5) |
| 14 | Test QEMU honesto: skip rc=77, sin falso positivo | `iso-builder/tests/test-boot-qemu.sh:81-86,94-129,131-136` | ✅ |
| 15 | Builder declaró que **no** hubo arranque real (firmware ausente) | `docs/reports/REPORT-010...:176-178`, `:196-200`; README `iso-builder/README.md:128-131` | ✅ |
| 16 | RAM/almacenamiento: SquashFS zstd RO, ZRAM temprano, sin descomprimir en tmpfs | El diff no toca `build-initramfs.sh` salvo la línea de `source` (`:28-29`); initramfs sigue siendo `cpio.zst` (`build-iso.sh:200,235`) | ✅ (sin regresión) |
| 17 | Sin bloatware nuevo | No se añaden dependencias; solo scripts bash y documentación | ✅ |

## 2. Dictamen técnico sobre H-1 (el punto crítico)

**Veredicto: el builder estaba en lo cierto; la revisión de Sprint 2 estaba
invertida en el mapeo decimal.** No acepté la afirmación: reproduje un catálogo
real.

### 2.1 Evidencia empírica (Docker `alpine:3.22`, `apk add xorriso syslinux dosfstools`)

ISO híbrida generada con `xorriso -as mkisofs -isohybrid-mbr … -b isolinux.bin
-no-emul-boot -boot-info-table -eltorito-alt-boot -e efi.img -no-emul-boot
-isohybrid-gpt-basdat`. `report_el_torito` situó el catálogo en LBA variable
(33 en mi reproducción; 36 en la del builder — el LBA depende del diseño de la
ISO, no es fijo, ver nit N4). Volcado de los primeros 128 bytes del catálogo:

```text
entry 0: id=0x01 platform=0x00   -> validation entry (BIOS), key 55 aa en 30-31
entry 1: id=0x88 platform=0x00   -> initial/default entry, 0x88 = BOOTABLE (BIOS)
entry 2: id=0x91 platform=0xef   -> section header final, plataforma EFI 0xEF
entry 3: id=0x88 platform=0x00   -> section entry, 0x88 = BOOTABLE (EFI)
MBR @510 = 55 aa ; GPT @512 = "EFI PART"
```

Esto confirma, byte a byte:

* `0x88` (136) **es** el indicador arrancable; `0x91` (145) es cabecera de
  sección; `0x98` (152) no aparece ni está definido. Coincide con EDK2
  `ELTORITO_ID_SECTION_BOOTABLE=0x88`, `…HEADER=0x90`, `…HEADER_FINAL=0x91`.
* La plataforma `0xEF` de EFI vive en la **section header (`0x91`)**, no en la
  validation entry (`0x01`).

### 2.2 El bug real (confirmado en el código anterior)

`git show main:kernel/make-usb.sh` contenía:

```bash
[ "$id" = "1" ] || [ "$id" = "136" ] || continue
[ "$id" = "136" ] && has_boot=1
if [ "$id" = "1" ] && [ "$platform" = "239" ]; then has_efi=1; fi
```

Es decir: el código **sí** marcaba `has_boot=1` con `0x88` (la revisión de
Sprint 2 afirmaba lo contrario) y buscaba `platform=239` (0xEF) sobre una
*validation entry* (`id=1`), donde xorriso **nunca** la escribe. Por tanto la
detección EFI por El Torito fallaba en medios reales y dependía del fallback
GPT; además no validaba `0x55AA` ni checksum y no exigía entrada BIOS. El
diagnóstico del builder en `docs/reports/REPORT-010...:60-65` es correcto y
está respaldado por el código anterior.

### 2.3 Corrección verificada

* Parser conforme a spec: `kernel/lib/iso-check.sh:22-28,103-129`.
* Checksum/key de la validation entry: `:61-71` — pasó con la ISO real.
* BIOS + EFI + MBR: `:120-123,132-140` — el validador devolvió `rc=0` con la
  ISO real y `rc=1` (`no hybrid MBR signature…`) al poner a cero `55AA`.
* Fallback GPT en offset 512 verificado: bytes `45 46 49 20 50 41 52 54`
  (`EFI PART`) en LBA 1, justo después del `55 aa` en 510.
* Los tests sintéticos **ya no se autocorrelacionan** con un valor erróneo:
  `iso-builder/tests/test-el-torito.sh:43-46` fija `0x88`=arrancable y
  `0x91`/`0x98`=no arrancable, y sus fixture (`tests/lib/fixtures.sh:32-46,52-72`)
  replican el volcado real (validación `01 00`, entrada `88 00`, cabecera
  `91 ef`, entrada `88 00`). Comprobación adicional: `test-el-torito.sh:66`
  demuestra que el GPT no rescata un catálogo no arrancable (el falso positivo
  antiguo).

## 3. Otros hallazgos con evidencia

* **volume-id:** `ta_volid_validate` (`lib/volume-id.sh:16-27`) rechaza vacío,
  `>32`, no imprimibles, `/` y `-` inicial; `ta_volid_slug` (`:30-38`) produce
  un componente de fichero seguro usado en `build-iso.sh:108`; `ta_grub_quote`
  (`:43-48`) escapa `\` y `"` y se aplica en `boot-config.sh:29,39`. Los tests
  (`test-volume-id.sh:34-79`) confirman inyección neutralizada (`linux`/`initrd`
  únicos, comilla escapada) y `rc=2` del builder. Sin inyección en rutas ni GRUB.
* **ta_require:** el override `lib/contract.sh:12-21` se carga *después* de
  `extensions/lib/common.sh` en ambos scripts (`build-iso.sh:33-35`,
  `build-initramfs.sh:27-29`), por lo que `ta_have` existe y el `exit 3` prevalece.
  `test-static.sh:77-108` verifica `rc=3` en los dos scripts y en la llamada
  directa. `extensions/lib/common.sh:23-31` sigue con `ta_die` → `rc=1`, pero
  está **fuera de ámbito** y el propio reporte lo marca como pendiente
  (`REPORT-010:141-142,201-202`). Coherente dentro de la rama (ver nit N5).
* **QEMU:** `test-boot-qemu.sh` calcula `skip_reasons` (`:81-86`) y sale `77` con
  mensaje explícito si faltan qemu/OVMF/ISO (`:131-136`); cuando sí ejecuta,
  `boot_marker` (`:90-92`) exige banner de kernel **y** cesión a `/init`, de modo
  que un arranque fallido se marca `bad`, no `ok` (`:99-104,123-128`). Sin falso
  positivo. En este host se omitió el arranque real por ausencia de firmware,
  declarado por el builder. **Pendiente de CI**, no bloqueante.

## 4. Hallazgos por severidad

No hay hallazgos **Critical/High/Medium**. Ninguna de las cuatro condiciones de
bloqueo de `AGENTS.md` se cumple: no hay violación GPLv3, no hay código Rust/musl
que compilar en esta rama, no se observó fallo de arranque (no se ejecutó), y no
hay incremento de RAM.

### Nits (Low / Info) — no frenan el merge

* **N1 (Low, `iso-builder/lib/volume-id.sh:43-48`):** `ta_grub_quote` escapa `\`
  y `"`, pero no `$`. GRUB expande variables `$var` incluso dentro de comillas
  dobles, por lo que un `--volume-id` con `$` (permitido por el validador)
  podría alterar el `--label` efectivo. No hay ruptura de comillas ni inyección
  de comandos, pero se recomienda escapar también `$` (o rechazarlo) si se quiere
  fidelidad literal de la etiqueta.
* **N2 (Low, `kernel/lib/iso-check.sh:132-135`):** el fallback GPT marca `has_efi`
  ante cualquier `"EFI PART"` en LBA 1 sin verificar que exista una partición ESP
  real en la tabla GPT. Riesgo teórico de falso positivo en híbridos GPT sin ESP;
  las ISOs reales de `xorriso` llevan además la sección EFI `0xEF`, así que no
  afecta al caso soportado.
* **N3 (Info, `kernel/lib/iso-check.sh:59-70`):** el checksum usa `od -tu2`
  dependiente del *endianness* del host; está documentado y el target es
  `x86_64`, pero la librería quedaría expuesta en un host big-endian. Aceptable.
* **N4 (Info, `docs/reports/REPORT-010...:50`):** el informe cita «catálogo en
  LBA 36» como si fuera fijo; el LBA depende del tamaño del árbol ISO (en mi
  reproducción fue 33). La estructura de bytes es idéntica; conviene redactarlo
  como «LBA variable (p. ej. 36)».
* **N5 (Info, `extensions/lib/common.sh:23-31` vs `iso-builder/lib/contract.sh:12-21`):**
  queda una inconsistencia transversal: `extensions/` sigue devolviendo `rc=1`
  en `ta_require`. Documentada y fuera de ámbito; encolar su propagación cuando
  esa ruta vuelva a estar disponible.

## 5. Veredicto

**APPROVED-WITH-NITS.** La rama es apta para fusión en `integration`. H-1 estaba
bien diagnosticado por el builder y el fix es correcto, verificado contra un
catálogo El Torito real de `xorriso`. Tests reproducidos: 49/0/1 skip. Sin
violaciones de licencia, sin regresión de RAM/almacenamiento y sin arranque
observado que falle. El arranque real BIOS/UEFI queda **pendiente de CI**
(firmware ausente en este host), con comandos reproducibles ya documentados.
Los nits N1–N5 se encolan como tareas futuras sin frenar el avance.
