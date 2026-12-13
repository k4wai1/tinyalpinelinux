# REPORT-010 — Boot and USB hardening (Sprint 3)

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

| Campo | Valor |
|---|---|
| Rama | `feat/sprint3-iso-usb-fixes` |
| Base | `main` @ `e832c3b` |
| Ámbito | `kernel/**`, `iso-builder/**`, este informe |
| Licencia | GPL-3.0-or-later (cabecera SPDX en cada script nuevo) |
| Agente | builder (DeepSeek) |
| Fecha | 2026-12-13 |

## 1. Resumen

Se corrige la detección El Torito de `kernel/make-usb.sh` (hallazgo **H-1** de
`REVIEW-feat-sprint2-hardening.md`), se endurece `--volume-id` en
`iso-builder/`, se unifica el contrato de código de salida de `ta_require` en
el ámbito del constructor ISO, y se añade una batería de tests (El Torito,
volumen, coherencia BIOS+UEFI, fail-closed y arranque QEMU/OVMF con *skip*
explícito cuando faltan herramientas).

Resultado: **49 comprobaciones unitarias/estáticas en verde** y **1 suite de
arranque real omitida de forma explícita** (`qemu-system-x86_64` y OVMF no
están instalados en este host). No se instaló nada en el host; la ISO real de
evidencia se generó en un contenedor transitorio `alpine:3.22`.

## 2. H-1 — Indicador de arranque El Torito

### 2.1 Causa real (la revisión acertó el síntoma, no el mapeo)

La revisión H-1 afirmaba que `0x88` (136) era «no arrancable» y que `0x98`
(152) / `0x91` (145) eran arrancables. La especificación El Torito 1.0 dice lo
contrario:

* Entrada *initial/default* y entradas de sección: byte 0 = **`0x88`
  arrancable**, `0x00` no arrancable (El Torito 1.0 §2.3/§2.4).
* Entrada *section header*: byte 0 = `0x90` (más cabeceras) o `0x91` (última
  cabecera) y byte 1 = plataforma (`0x00` BIOS, `0xEF` EFI) (El Torito 1.0
  §2.1). `0x91` **no es** una entrada de arranque; `0x98` no está definido.

Esto coincide con las constantes de EDK2
(`MdePkg/Include/IndustryStandard/ElTorito.h`):
`ELTORITO_ID_SECTION_BOOTABLE = 0x88`,
`ELTORITO_ID_SECTION_HEADER = 0x90`,
`ELTORITO_ID_SECTION_HEADER_FINAL = 0x91`.

Volcado de una ISO híbrida real generada con `xorriso -as mkisofs`
(isolinux + EFI + `-isohybrid-mbr` + `-isohybrid-gpt-basdat`), catálogo en
LBA 36:

```text
0 01 00 ...  validation entry, platform 0x00 (BIOS)
1 88 00 ...  initial/default entry, 0x88 = BOOTABLE
2 91 ef ...  section header final (0x91), platform 0xEF (EFI)
3 88 00 ...  section entry, 0x88 = BOOTABLE
MBR 55aa  GPT "EFI PART"
```

El código antiguo (`kernel/make-usb.sh`, antes de este cambio) sí marcaba
`has_boot=1` con `0x88`, pero **no detectaba EFI por El Torito**: buscaba la
plataforma `0xEF` en una *validation entry* (`id = 0x01`), cuando xorriso la
publica en una *section header* (`0x91`). Por eso dependía del *fallback* GPT, y
además no validaba `0x55AA`/checksum de la entrada de validación ni exigía una
entrada BIOS arrancable. Esos eran los defectos reales.

### 2.2 Corrección

La lógica se movió a una librería *sourceable* para poder testearla:
`kernel/lib/iso-check.sh`.

* Constantes conforme a la especificación: `kernel/lib/iso-check.sh:24-31`.
* `ta_iso_validation_ok()` valida clave `0x55AA` y checksum de 16 palabras:
  `kernel/lib/iso-check.sh:61-71`.
* Parser del catálogo: la plataforma de la *validation entry* aplica a la
  entrada inicial; cada *section header* (`0x90`/`0x91`) cambia la plataforma
  de las entradas siguientes; solo `0x88` cuenta como arranque:
  `kernel/lib/iso-check.sh:103-129`.
* Se exige arranque BIOS, arranque EFI (sección `0xEF` **o** GPT) y firma MBR
  `0x55AA`: `kernel/lib/iso-check.sh:137-140`.
* `make-usb.sh` consume la librería (`kernel/make-usb.sh:38-39`) y llama a
  `ta_iso_check_hybrid` (`kernel/make-usb.sh:97-99`).

Validación contra la ISO real: `ta_iso_check_hybrid` devuelve `rc=0`. Una ISO
El Torito sin MBR híbrido devuelve `rc=1` con
`no hybrid MBR signature (0x55AA at offset 510)`.

### 2.3 Tests

`iso-builder/tests/test-el-torito.sh` construye catálogos sintéticos que
replican el volcado anterior y comprueba:

* `0x88` arrancable, `0x00` no, `0x91` (cabecera) no, `0x98` (indefinido) no
  (`test-el-torito.sh:43-46`).
* Híbrido BIOS+EFI aceptado (`:50`); catálogo todo `0x00` rechazado (`:54`).
* EFI-only sin BIOS rechazado (`:58`); sección EFI `0x00` sin GPT rechazada
  (`:62`); **GPT no rescata un catálogo no arrancable** (`:66`).
* BIOS arrancable + GPT ESP aceptado (`:70`); `0x91` sola rechazada (`:74`).
* MBR ausente rechazado (`:78`); clave/checksum inválidos rechazados (`:82`).

## 3. `--volume-id`: validación, slug de ruta y escape GRUB

Antes, `--volume-id` se interpolaba en la ruta de salida
(`tinyalpine-${VOLID,,}.iso`) y en `grub.cfg` mediante un heredoc, sin
validación ni escape (inyección de comandos GRUB y rutas con `/`).

Ahora:

* `ta_volid_validate()` exige 1–32 caracteres ASCII imprimibles, sin `/`, sin
  caracteres de control y sin `-` inicial (defensa contra inyección de
  opciones): `iso-builder/lib/volume-id.sh:16-27`.
* `ta_volid_slug()` deriva un componente de fichero seguro
  (`[a-z0-9._-]`): `iso-builder/lib/volume-id.sh:30-38`; se usa en
  `iso-builder/build-iso.sh:108`.
* `ta_grub_quote()` escapa `\` y `"`: `iso-builder/lib/volume-id.sh:43-48`.
* `ta_write_grub_cfg()` aplica el escape antes de escribir
  `search --no-floppy ... --label "..."`:
  `iso-builder/lib/boot-config.sh:27-41`.
* `build-iso.sh` valida antes de construir (`iso-builder/build-iso.sh:97-99`).

Tests (`iso-builder/tests/test-volume-id.sh`): valores válidos con espacios y
comillas, rechazo de vacío, `-rf`, `/etc/passwd`, `../../etc/passwd`, newline,
tab, UTF-8 y >32 bytes; slug seguro; `grub.cfg` malicioso sigue pasando
`ta_check_grub_cfg` con **una sola** línea `linux`/`initrd` y comilla escapada;
`build-iso.sh --volume-id /etc|-rf --check` devuelve `rc=2`.

## 4. Contrato de `ta_require`

`build-iso.sh` y `build-initramfs.sh` documentan `3 = missing tools`, pero
`extensions/lib/common.sh:ta_require()` salía con `1`. `extensions/` queda
**fuera del ámbito de ficheros** de esta rama, así que no se modificó:
se añadió un *override* local `iso-builder/lib/contract.sh:12-21` (se carga
después de `common.sh`) que sale con `rc=3`, y ambos scripts lo importan
(`iso-builder/build-iso.sh:34-35`, `iso-builder/build-initramfs.sh:28-29`).
`build-iso.sh` usa `ta_require` en `require_tools`
(`iso-builder/build-iso.sh:117-125`).

Tests (`iso-builder/tests/test-static.sh:84-108`): con un `PATH` que solo
contiene el resolutor de scratch, `build-iso.sh --check` y
`build-initramfs.sh` salen con `rc=3`, y la llamada directa a `ta_require`
también. **Pendiente recomendado:** aplicar el mismo `rc=3` en
`extensions/lib/common.sh` cuando esa ruta vuelva a estar en ámbito.

## 5. Test de arranque BIOS/UEFI (QEMU + OVMF)

`iso-builder/tests/test-boot-qemu.sh`:

1. Ejecuta siempre la comprobación estática del ISO: firma ISO9660, MBR
   `55AA`, El Torito BIOS+EFI (`test-boot-qemu.sh:50-66`).
2. Si existen `qemu-system-x86_64`, firmware OVMF y una ISO real
   (`TA_TEST_ISO`), arranca **de verdad** en modo headless con `timeout 180` y
   exige banner de kernel + cesión a `/init` (`boot_marker`,
   `test-boot-qemu.sh:90-94`).
3. Si falta cualquiera, imprime `SKIP real boot test: ...` y sale con
   `rc=77` (skip explícito, **no** falso positivo): `test-boot-qemu.sh:130-135`.

Comandos reproducibles (también en la cabecera del script):

```sh
# BIOS
timeout 180 qemu-system-x86_64 -m 1024 -cdrom "$TA_TEST_ISO" \
  -boot order=d -nographic -no-reboot

# UEFI con par CODE/VARS
cp OVMF_VARS.fd vars.fd
timeout 180 qemu-system-x86_64 -m 1024 \
  -drive if=pflash,format=raw,readonly=on,file=OVMF_CODE.fd \
  -drive if=pflash,format=raw,file=vars.fd \
  -cdrom "$TA_TEST_ISO" -boot order=d -nographic -no-reboot

# UEFI con firmware combinado
timeout 180 qemu-system-x86_64 -m 1024 -bios OVMF.fd \
  -cdrom "$TA_TEST_ISO" -boot order=d -nographic -no-reboot
```

En este host no se ejecutó el arranque real: `qemu-system-x86_64`,
`xorriso`, `mksquashfs` y OVMF no están instalados. La coherencia estática
BIOS+UEFI sí se validó (sección 6).

## 6. Tests ejecutados

Comando: `iso-builder/tests/run-tests.sh --with-qemu`

| Suite | Resultado |
|---|---|
| `test-el-torito.sh` | 13 pasados, 0 fallos |
| `test-volume-id.sh` | 22 pasados, 0 fallos |
| `test-static.sh` | 11 pasados, 0 fallos (incluye `bash -n` de 17 scripts) |
| `test-boot-qemu.sh` | 3 estáticos pasados + `SKIP` real (`rc=77`) |
| **Total** | **49 comprobaciones, 0 fallos, 1 skip explícito** |

Además, con Docker `alpine:3.22` (sin instalar nada en el host) se generó una
ISO híbrida real con `xorriso` + `syslinux`; el nuevo validador la aceptó
(`rc=0`) y rechazó una ISO sin MBR (`rc=1`).

## 7. Pendientes

* Ejecutar el arranque real BIOS/UEFI en CI con `qemu-system-x86` + `ovmf` y
  una ISO construida por `iso-builder/build-iso.sh`; el comando está listo en
  `iso-builder/tests/test-boot-qemu.sh`.
* Propagar el contrato `rc=3` de `ta_require` a `extensions/lib/common.sh`
  cuando esa ruta esté en ámbito (hoy se compensa con el override local).
* El informe `REVIEW-feat-sprint2-hardening.md` (H-1) contiene un mapeo decimal
  invertido; este informe deja la evidencia de especificación y el volcado real
  para su corrección documental.
