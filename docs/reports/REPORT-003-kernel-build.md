<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-003 — Construcción reproducible del kernel TinyAlpine

- **Proyecto:** TinyAlpine — Dominio A (kernel)
- **Rama:** `feat/kernel-builder`
- **Base:** `main` @ `b0d43fd`
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Ámbito:** `kernel/` + este informe
- **Estado:** scripts completos y validados estáticamente. **Sin compilación ni arranque QEMU** por falta de `flex`/`bison`/`qemu-system-x86_64` en el host (ver §2). Se documentan comandos exactos y métricas esperadas.

---

## 1. Resumen ejecutivo

| Entregable | Estado | Validación |
|---|---|---|
| `kernel/build.sh` | Completo | `bash -n` OK; `--check` OK; descarga+sha256 probados con mirror local; aborto por toolchain ausente verificado (exit 3) |
| `kernel/configs/tinyalpine.config` | Completo (148 símbolos) | validador estructural propio OK; aserciones de `build.sh --check` OK |
| `kernel/make-usb.sh` | Completo | `bash -n` OK; `--help` OK; rechazo de dispositivo no-bloqueante, `/dev/null` e ISO sin firma verificados (exit 4) |
| Build real `bzImage`+módulos | **No ejecutado** | `flex`/`bison` ausentes; no se instala nada (regla 6) |
| Arranque QEMU `-m 512` | **No ejecutado** | `qemu-system-x86_64` ausente; no se instala nada (regla 6) |

**Versión anclada:** Linux **6.18.67** (serie longterm 6.18.x, la misma que usa Tiny Core 17.1 en REPORT-001), con SHA-256 fijado:

```
5101aecb9198c8153f6915b5f5186333b8e5f01b7f19ae465f39c14dc3a0a54c  linux-6.18.67.tar.xz
```

Fuente del digest: `https://cdn.kernel.org/pub/linux/kernel/v6.x/sha256sums.asc` (línea verificada el 2026-12-13, anexo §12).

---

## 2. Estado real del entorno (evidencia)

Host de ejecución (no es la máquina de 2 GB objetivo, pero es modesta):

| Dato | Valor |
|---|---|
| `uname -a` | `Linux usb 5.10.246-loc-os #1 SMP PREEMPT x86_64` |
| CPU | `nproc = 2` |
| RAM total / disponible | 1740 MB / ~320 MB (hay swap: 1335 MB libres) |
| `gcc` | 14.2.0 |
| `make` | GNU Make 4.4.1 |
| `bash` | 5.2.37 |

Herramientas del kernel:

| Herramienta | Estado | Consecuencia |
|---|---|---|
| `make`, `gcc`, `ld`, `bc` | OK | base de compilación presente |
| `flex`, `bison` | **AUSENTES** | Kconfig no puede regenerarse ⇒ `make defconfig`/`olddefconfig` fallan ⇒ **build imposible** |
| `qemu-system-x86_64` | **AUSENTE** | sin prueba de arranque |
| `depmod` | **AUSENTE** | `modules_install` copia pero no genera `modules.dep` |
| `curl`, `tar`, `xz`, `sha256sum` | OK | descarga/verificación/extracción viables |
| `zstd`, `gzip`, `cpio`, `size` | OK | compresión y medición viables |

Salida literal de `kernel/build.sh --check`:

```text
Required for compile (make/gcc/bc/flex/bison/ld):
  make       OK   /usr/bin/make
  gcc        OK   /usr/bin/gcc
  ld         OK   /usr/bin/ld
  bc         OK   /usr/bin/bc
  flex       MISSING
  bison      MISSING
...
STATUS: NOT READY (2 issue(s) above; nothing was installed)
```

> **Decisión (regla dura 6):** no se instala toolchain ni se lanza una compilación
> parcial. `build.sh` detecta la ausencia, imprime el comando de instalación para
> un *build host* y sale con código `3` **sin** haber instalado nada. Verificado
> de extremo a extremo con un mirror local (§10.1).

---

## 3. Artefactos entregados

| Archivo | Función |
|---|---|
| `kernel/build.sh` | Descarga reproducible + verificación SHA-256 + config + build + medición + empaquetado (+ QEMU opcional) |
| `kernel/configs/tinyalpine.config` | Fragmento de configuración mínimo TinyAlpine (148 símbolos) |
| `kernel/make-usb.sh` | Grabador de ISO híbrida BIOS/UEFI a dispositivo de bloque, con comprobaciones de seguridad |
| `docs/reports/REPORT-003-kernel-build.md` | Este informe |

Todos con `SPDX-License-Identifier: GPL-3.0-or-later`. Los scripts no escriben nada
en el repositorio: todo va a `TINYALPINE_SCRATCH` (por defecto
`/tmp/opencode/sprint1-kernel`). No se versionan binarios, ISOs ni kernels.

---

## 4. `kernel/build.sh` — diseño y flujo

### 4.1 Pipeline

```text
[1] parseo de opciones + rutas absolutas derivadas
[2] --check  -> informe estático (sin red, sin build)          [seguro en cualquier host]
[3] download -> curl kernel.org + SHA-256 fijado (fail-closed)
[4] extract  -> tar -xJf en <scratch>/src/linux-<ver>
[5] config   -> make defconfig|tinyconfig
                + scripts/kconfig/merge_config.sh -m
                + make olddefconfig
                + aserciones estrictas (falla si un invariante no queda activo)
[6] build    -> make -jN bzImage modules
[7] install  -> make modules_install INSTALL_MOD_PATH=<stage>
[8] measure  -> tamaño bzImage/vmlinux/módulos + text/data/bss -> metrics.txt
[9] package  -> tar.zst (o tar.gz) + sha256
[10] qemu    -> opcional, sólo si --qemu y el binario existe
```

### 4.2 Reproducibilidad

- **Versión y digest fijados** en el script (`DEFAULT_VERSION`, `PINNED_SHA256_*`).
  `--version`/`--sha256` permiten override explícito; si la versión no está
  anclada, se lee `sha256sums.asc` del mirror y se exige coincidencia.
- **Verificación fail-closed:** cualquier discrepancia de SHA-256 aborta antes de
  extraer o compilar.
- **Timestamp determinista:** `KBUILD_BUILD_TIMESTAMP` derivado de
  `TINYALPINE_SOURCE_DATE_EPOCH` (por defecto `1735689600` = 2025-01-01 UTC),
  más `KBUILD_BUILD_USER/HOST=tinyalpine`.
- **Sin root:** el build corre como usuario normal; sólo `make-usb.sh` requiere root.
- **Sin instalación de paquetes:** si falta toolchain, sale con código `3`.

### 4.3 Aserciones de configuración

Tras `olddefconfig`, el script **falla** si no se cumple, entre otros:

```text
CONFIG_CC_OPTIMIZE_FOR_SIZE=y   CONFIG_IKCONFIG=y        CONFIG_IKCONFIG_PROC=y
CONFIG_KERNEL_ZSTD=y           CONFIG_RD_ZSTD=y          CONFIG_BLK_DEV_INITRD=y
CONFIG_SWAP=y                  CONFIG_ZRAM=y             CONFIG_ZRAM_BACKEND_ZSTD=y
CONFIG_ZRAM_DEF_COMP="zstd"    CONFIG_TMPFS=y            CONFIG_DEVTMPFS=y
CONFIG_SQUASHFS=y              CONFIG_OVERLAY_FS=y       CONFIG_BLK_DEV_LOOP=y
CONFIG_EXT4_FS=y
```

Esto convierte el `.config` en un contrato verificable y evita que un cambio de
`defconfig` upstream rompa silenciosamente el modelo volátil.

### 4.4 Comandos

```bash
# Informe de disponibilidad (seguro, no descarga ni compila)
kernel/build.sh --check

# Construcción completa (host con toolchain; requiere ~2.5 GB libres y ≥2 GB RAM)
TINYALPINE_SCRATCH=/tmp/opencode/sprint1-kernel kernel/build.sh -j2

# Sólo descargar + verificar + extraer
kernel/build.sh --download-only

# Sólo generar .config (para inspección/CI de config)
kernel/build.sh --config-only

# Build + arranque QEMU con un initramfs propio
kernel/build.sh --qemu --initramfs /ruta/initramfs.cpio.zst
```

---

## 5. `kernel/configs/tinyalpine.config` — estrategia y NITs

### 5.1 Aplicación

Se aplica con `merge_config.sh` sobre `defconfig` (por defecto) o `tinyconfig`
(`--base tinyconfig`, experimental: `tinyconfig` desactiva PCI/ACPI y requiere
más símbolos manuales). `defconfig` es la base recomendada para obtener un kernel
que arranque en QEMU y en hardware modesto.

### 5.2 NITs de hy4 resueltos

| NIT (REVIEW-research-tinycore-corepure64) | Resolución |
|---|---|
| **NIT-1**: REPORT-001 afirmaba `CC_OPTIMIZE_FOR_*` = `(perf)` | El fragmento fija `CONFIG_CC_OPTIMIZE_FOR_SIZE=y` y desactiva `..._FOR_PERFORMANCE`. Tiny Core ya compilaba `_SIZE`; ahora TinyAlpine lo garantiza. |
| **NIT-2**: el resumen de REPORT-001 citaba un símbolo de elección de zstd inexistente como valor de runtime | El fragmento usa la **cadena** `CONFIG_ZRAM_DEF_COMP="zstd"` como valor efectivo y **no** fija el símbolo de elección. |

**Cómo se garantiza zstd sin fijar el símbolo de elección.** `CONFIG_ZRAM_DEF_COMP`
es una cadena derivada de una elección de Kconfig. Para que `olddefconfig` no la
revierta a `lzo-rle`, el fragmento **desactiva todos los backends de compresión
salvo zstd**:

```text
CONFIG_ZRAM_BACKEND_ZSTD=y
# CONFIG_ZRAM_BACKEND_LZO is not set
# CONFIG_ZRAM_BACKEND_LZ4 is not set
# CONFIG_ZRAM_BACKEND_LZ4HC is not set
# CONFIG_ZRAM_BACKEND_DEFLATE is not set
# CONFIG_ZRAM_BACKEND_842 is not set
CONFIG_ZRAM_DEF_COMP="zstd"
```

Al quedar zstd como único backend visible, `Kconfig` selecciona zstd como
compresor por defecto y regenera la cadena `"zstd"` de forma consistente. Así el
valor de runtime es el correcto sin necesidad de escribir el símbolo de elección
en el fragmento.

### 5.3 Opciones clave

| Área | Opciones principales | Motivo |
|---|---|---|
| **Tamaño** | `CC_OPTIMIZE_FOR_SIZE=y`; `# DEBUG_KERNEL`, `# DEBUG_INFO*`, `# FTRACE`, `# KPROBES`, `# KALLSYMS_ALL`, `# STACKTRACE`, `# DEBUG_FS`, `# BPF_SYSCALL` | binario y RAM menores |
| **Auditoría** | `IKCONFIG=y`, `IKCONFIG_PROC=y` | `/proc/config.gz` reproducible (Tiny Core no lo tenía) |
| **Compresión** | `KERNEL_ZSTD=y`; `RD_ZSTD=y`; `INITRAMFS_COMPRESSION_ZSTD=y`; resto de `RD_*`/`KERNEL_*` desactivados | bzImage/initrd zstd |
| **Memoria** | `SWAP=y`, `ZRAM=y`, `ZSMALLOC=y`, `ZRAM_BACKEND_ZSTD=y`, `ZRAM_DEF_COMP="zstd"`, `ZRAM_WRITEBACK=y`; `# TRANSPARENT_HUGEPAGE` | ZRAM zstd desde arranque temprano (AGENTS §1.3) |
| **Root volátil** | `TMPFS=y`, `TMPFS_XATTR`, `TMPFS_POSIX_ACL`, `DEVTMPFS`, `DEVTMPFS_MOUNT`, `BLK_DEV_INITRD=y` | root en RAM + `/dev` |
| **Extensiones** | `SQUASHFS=y`, `SQUASHFS_ZSTD/XZ/LZ4/ZLIB`, `SQUASHFS_XATTR`, `OVERLAY_FS=y`, `BLK_DEV_LOOP=y` | montar `.sqfs` en solo lectura vía loop+overlay (AGENTS §1.3) |
| **Persistencia/USB** | `EXT4_FS=y`, `EXT4_FS_POSIX_ACL`, `ISO9660_FS=m`, `FAT_FS/VFAT_FS/MSDOS_FS=m`, `EFI_PARTITION=y` | disco/USB/EFI |
| **Virtualización** | `VIRTIO_PCI=y`, `VIRTIO_BLK=y`, `VIRTIO_CONSOLE=y`, `DRM_VIRTIO_GPU=m`, `VIRTIO_NET=m`, `VIRTIO_INPUT=m`, `HW_RANDOM_VIRTIO=m` | QEMU con root virtio directo |
| **Consola/EFI** | `EFI=y`, `EFI_STUB=y`, `DRM=y`, `DRM_SIMPLEDRM=y`, `FB_EFI=y`, `FRAMEBUFFER_CONSOLE=y`, `SERIAL_8250_CONSOLE=y` | BIOS+UEFI híbrido, consola serie para QEMU |
| **Almacenamiento/entrada** | `ATA=m`, `SATA_AHCI=m`, `ATA_PIIX=m`, `BLK_DEV_NVME=m`, `USB_STORAGE=m`, `USB_XHCI/EHCI/OHCI=m`, `INPUT_EVDEV=y`, `HID_GENERIC=m`, `USB_HID=m` | hardware modesto real |
| **Red** | `NET/INET/UNIX/PACKET=y`, `E1000/E1000E/R8169=m`; `# IPV6`, `# WIRELESS`, `# CFG80211`, `# MAC80211`, `# BT` | red mínima sin wireless |
| **Scheduler** | `SMP=y`, `HZ_250=y`, `PREEMPT_VOLUNTARY=y`, `SLUB=y`, `SLAB_MERGE_DEFAULT=y` | 2 núcleos, baja latencia |
| **Endurecimiento** | `HARDENED_USERCOPY=y`, `RANDOMIZE_BASE=y`, `STRICT_KERNEL_RWX=y` | seguridad barata |
| **Módulos** | `MODULES=y`, `MODULE_COMPRESS=y`, `MODULE_COMPRESS_ZSTD=y`, `MODULE_COMPRESS_ALL=y`, `MODULE_DECOMPRESS=y`, `# MODULE_SIG` | `.ko.zst` al instalar; sin firma obligatoria |
| **Bloatware off** | `# SOUND`, `# KVM`, `# XEN`, `# HYPERV`, `# MD`, `# BLK_DEV_DM`, `# DRM_AMDGPU`, `# DRM_NOUVEAU`, `# HIBERNATION`, `# SUSPEND` | recorte de drivers/servicios no usados |

### 5.4 Validación estática del fragmento

- 218 líneas, **148 símbolos**, sin claves duplicadas y con formato válido
  (`=y|m|n|"cadena"|entero`) — validador Python propio: `RESULT: OK`.
- Todas las aserciones de `build.sh --check` sobre el fragmento: `OK`.
- El símbolo de elección que hy4 marcó como problemático **no aparece** en los
  archivos del dominio (comprobado con `grep`).

---

## 6. `kernel/make-usb.sh` — grabador seguro

### 6.1 Modelo

Escribe una **ISO híbrida BIOS/UEFI** (salida de `iso-builder`, Dominio E) con
`dd` sobre un **disco completo**, tras validar el objetivo. No construye la ISO.

### 6.2 Comprobaciones (en orden, fail-closed)

1. ISO existe, es fichero regular, legible y no vacío.
2. Firma ISO9660 en `0x8001` = `CD001` (salvo `--force-iso`).
3. El destino existe y es **dispositivo de bloque** (`-b`), no partición
   (`/sys/class/block/<dev>/partition` ausente).
4. Rechaza dispositivos virtuales (`loop/ram/zram/nbd/dm-/md/sr`) salvo
   `--allow-virtual` (sólo pruebas).
5. Destino escribible y no read-only (`/sys/class/block/<dev>/ro`).
6. **Nada montado:** el destino ni sus hijos (`lsblk -nrpo NAME,MOUNTPOINT`).
7. **No es el disco del sistema:** resuelve los discos de `/`, `/boot`,
   `/boot/efi`, `/home`, `/var` y de todas las swaps (`findmnt`+`lsblk`+`/proc/swaps`)
   y aborta si coincide con el destino.
8. Capacidad: `blockdev --getsize64` (o `/sys/.../size`×512) ≥ tamaño ISO.
9. Resumen con modelo/serie/tamaño y `sha256` de la ISO.
10. Confirmación interactiva: hay que teclear el nombre exacto del dispositivo
    (`sdb`), salvo `--yes`. `--dry-run` ejecuta 1–9 y muestra el `dd` sin escribir.
11. Escritura: `dd bs=4M conv=fsync status=progress` + `sync` + `blockdev --rereadpt`.
12. `--verify`: compara `sha256` de la ISO con los primeros *N* bytes releídos del
    dispositivo.

### 6.3 Pruebas realizadas

| Caso | Resultado |
|---|---|
| `--help` | exit 0, ayuda completa |
| Falta `--device` | exit 2 |
| Fichero regular como destino | exit 4 `not a block device` |
| `/dev/null` como destino | exit 4 `not a block device` |
| ISO sin firma `CD001` | exit 4 `no ISO9660 signature` |

No se probó la escritura real ni la detección de disco de sistema porque el host
no expone un dispositivo de bloque desechable y no se usa `sudo`/loop mounts
(regla 5). Queda como tarea en un host con USB físico o loop device autorizado.

---

## 7. Métricas

### 7.1 Medidas reales en este host (estáticas)

| Métrica | Valor |
|---|---|
| Símbolos en el fragmento | 148 (218 líneas) |
| `bash -n` build.sh / make-usb.sh | OK / OK |
| `build.sh --check` | OK (sólo falla toolchain: `flex`, `bison`) |
| Descarga+SHA-256 (mirror local) | OK (correcto) / aborta (incorrecto) |
| Guard de toolchain | exit 3, sin instalar nada |
| Firma ISO9660 / rechazos USB | OK (4/4 casos negativos rechazados) |
| SHA-256 anclado 6.18.67 | `5101aecb…a54c` (coincide con kernel.org) |

### 7.2 Esperadas tras un build real (a validar en CI; **no medidas**)

| Métrica | Expectativa | Base |
|---|---|---|
| `bzImage` (zstd, `-Os`) | ~10–14 MB | Tiny Core 17.1 gzip = 7.5 MB con más drivers como módulos; `defconfig` añade subsistemas |
| `vmlinux` (sin comprimir) | ~30–45 MB | `-Os` sin debug |
| Módulos `.ko.zst` | ~40–80 MB según `defconfig` | `defconfig` compila muchos drivers como módulos |
| Kernel residente (texto+datos, sin debug) | ~18–24 MB RSS | REPORT-001 §8.4 |
| ZRAM zstd (metadatos + swap comprimido) | < 10 MB | REPORT-001 §8.4 |
| Initramfs mínimo | ~3–5 MB | REPORT-001 §8.4 |
| **Base total en reposo** | **≤ 130 MB** (objetivo AGENTS §1.3) | suma de las partidas anteriores |

> Las cifras de §7.2 son **estimaciones**, no mediciones. El script imprime los
> valores reales en `<scratch>/out/metrics.txt` (`bzImage_bytes`, `vmlinux_bytes`,
> `vmlinux_text/data/bss`, `modules_count`, `modules_bytes`, `stage_bytes`).

---

## 8. Resultados QEMU

**No ejecutado.** `qemu-system-x86_64` no está instalado y no se instala
(regla dura 6). `build.sh --qemu` está implementado y hace:

```bash
timeout 60 qemu-system-x86_64 -m 512 -smp 2 \
  -kernel <build>/arch/x86/boot/bzImage \
  [-initrd <initramfs>] \
  -nographic -no-reboot \
  -append "console=ttyS0 earlyprintk=serial panic=-1 loglevel=7"
```

Comando exacto de reproducción en un host con QEMU:

```bash
kernel/build.sh -j2
kernel/build.sh --qemu --initramfs /ruta/initramfs.cpio.zst
grep -m1 'Linux version' /tmp/opencode/sprint1-kernel/out/qemu-boot.log
```

Resultado esperado:

- **Con initramfs válido:** línea `Linux version 6.18.67-tinyalpine ...`, init
  arrancado, sin `Kernel panic`.
- **Sin initramfs:** `Kernel panic - not syncing: VFS: Unable to mount root fs`
  (esperado; demuestra que el kernel llega a montar root). El script lo advierte.

Métrica pendiente: `t_poweron → login` con `-m 512` (REPORT-001 §10 también la
dejó pendiente). No se inventa ninguna cifra de tiempo.

---

## 9. Uso de RAM esperado y riesgos

### 9.1 Presupuesto (reposo, objetivo ≤ 130 MB)

| Componente | Estimación | Nota |
|---|---|---|
| Kernel residente | ~18–24 MB | texto+datos, sin debug, `-Os` |
| Initramfs mínimo | ~3–5 MB | rootfs Rust estático + busybox mínimo |
| ZRAM zstd | < 10 MB | swap comprimido en RAM |
| MangoWC + lanzador + panel + daemons | ~30–50 MB | Rust/musl (Dominio C) |
| Extensiones SquashFS montadas | ~10–25 MB | no se copian a `/` |
| Margen tmpfs/usuario | resto | — |
| **Total objetivo** | **≤ 130 MB** | AGENTS §1.3 |

### 9.2 Riesgos

| Riesgo | Impacto | Mitigación |
|---|---|---|
| `defconfig` arrastra drivers no usados y módulos grandes | +tamaño y tiempo de build; presión de RAM si se cargan | `-Os`, `MODULE_COMPRESS_ZSTD`, y servir drivers como extensiones SquashFS (no embeber el árbol completo) |
| `tinyconfig` no habilita PCI/ACPI/virtio | kernel no arranca en QEMU/hardware | base por defecto `defconfig`; `tinyconfig` marcado experimental |
| Desactivar `RD_GZIP` (sólo zstd) | un initramfs gzip de terceros no arranca | TinyAlpine controla su initramfs (zstd); documentado |
| `# CONFIG_BPF_SYSCALL` | herramientas que usen eBPF fallan | base mínima; reactivable si Dominio D/B lo requiere |
| `# CONFIG_MD`/`# BLK_DEV_DM` | sin RAID/LVM/cifrado por device-mapper | no requerido por el modelo volátil; reactivable en extensión |
| `MODULE_SIG` desactivado | módulos sin firma | coherente con base de desarrollo; endurecer antes de release |
| Sin `depmod` en el host | `modules.dep` no generado | el paquete se genera igual; `depmod -a` en el sistema destino o CI |
| `build.sh` exige ~2.5 GB libres | el scratch `/tmp` es tmpfs (RAM) | usar `TINYALPINE_SCRATCH` en disco en el host de build |
| `make-usb.sh` usa `dd` | destrucción irreversible del destino | 12 comprobaciones fail-closed + confirmación tipada + `--dry-run`/`--verify` |

---

## 10. Limitaciones (con evidencia)

1. **Sin compilación.** `flex` y `bison` ausentes (`build.sh --check` →
   `STATUS: NOT READY`). No se instalaron (regla 6). No se descargó el tarball
   real de 6.18.67 para no llenar el `/tmp` tmpfs (~320 MB libres) con 140 MB +
   extracción; en su lugar se validó la ruta de descarga/verificación con un
   mirror local (§10.1).
2. **Sin QEMU.** `qemu-system-x86_64` ausente. No hay medición de arranque.
3. **Sin escritura USB real.** No se dispone de dispositivo de bloque desechable
   ni se usa `sudo`. Sólo se validaron las rutas de rechazo y `--help`.
4. **Config no resuelta por Kconfig.** Sin `flex`/`bison` no se puede ejecutar
   `merge_config.sh`+`olddefconfig`; la corrección de la lógica zstd-sólo-backend
   se argumenta desde `drivers/block/zram/Kconfig` de v6.18 (consultado) y se
   valida estructuralmente, pero el `.config` final debe confirmarse en CI.

### 10.1 Evidencia de la ruta descarga/verificación

Con un mirror local (`file://`) y un tarball sintético:

```text
[build] downloading file:///tmp/.../mirror/v9.x/linux-9.9.9.tar.xz
[build] sha256 OK: e3b8ea68...06f4
exit=0
--- con digest incorrecto ---
[build] ERROR: sha256 mismatch ... (expected 000...000, got e3b8ea68...06f4)
exit=1
--- sin toolchain de compilación ---
[build] missing required tools: flex bison
[build] NOT installing anything (2 GB host policy).
exit=3
```

---

## 11. Reproducción exacta

### 11.1 En un host de build (con toolchain y ≥2.5 GB libres)

```bash
apt install build-essential bc flex bison libelf-dev libssl-dev xz-utils zstd cpio
export TINYALPINE_SCRATCH=/var/tmp/tinyalpine-kernel
kernel/build.sh --check          # debe decir READY
kernel/build.sh -j2              # bzImage + modules + metrics + tar.zst
cat "$TINYALPINE_SCRATCH/out/metrics.txt"
```

### 11.2 Arranque QEMU (con initramfs de Dominio B/E)

```bash
kernel/build.sh --qemu --initramfs /ruta/initramfs.cpio.zst
grep -m1 'Linux version' "$TINYALPINE_SCRATCH/out/qemu-boot.log"
```

### 11.3 Grabación USB

```bash
# 1) inspección segura (sin escribir)
sudo kernel/make-usb.sh --iso out/tinyalpine.iso --device /dev/sdX --dry-run
# 2) escritura con confirmación tipada y verificación
sudo kernel/make-usb.sh --iso out/tinyalpine.iso --device /dev/sdX --verify
```

### 11.4 En este host (sólo validación estática)

```bash
bash -n kernel/build.sh
bash -n kernel/make-usb.sh
kernel/build.sh --check
kernel/make-usb.sh --iso /tmp/fake.iso --device /tmp/not-a-device   # exit 4 esperado
```

---

## 12. Anexo — evidencia de versión y digest

`kernel.org/releases.json` (2026-12-13): la serie **6.18.x** es `longterm`, con
última versión **6.18.67** (`https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.18.67.tar.xz`).

`sha256sums.asc` (línea literal):

```text
5101aecb9198c8153f6915b5f5186333b8e5f01b7f19ae465f39c14dc3a0a54c  linux-6.18.67.tar.xz
```

Commits atómicos de esta rama (formato AGENTS.md, trailers `Agent-Role`,
`Agent-Model`, `Review-Status: PENDING`):

1. `feat(kernel): add tinyalpine minimal kernel config fragment`
2. `feat(kernel): add reproducible kernel build script`
3. `feat(kernel): add safe hybrid iso usb writer`
4. `docs(reports): add REPORT-003 kernel build and validation`
