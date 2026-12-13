<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-001 — Auditoría Tiny Core Linux CorePure64 v16.x vs v17.x

- **Proyecto:** TinyAlpine — Dominio A (kernel)
- **Rama:** `research/tinycore-corepure64`
- **Rol:** builder (DeepSeek)
- **Fecha de auditoría:** 2026-12-12
- **Alcance:** ISOs oficiales x86_64 `CorePure64`, payloads de arranque (`vmlinuz64`, `modules64.gz`, `rootfs64.gz`, `corepure64.gz`), `.config` de kernel publicado, ciclo de arranque y propuesta de `.config` base mínimo coherente con el presupuesto de 130 MB RAM.
- **Licencia del material producido:** `GPL-3.0-or-later`

---

## 1. Resumen ejecutivo

| Pregunta | Respuesta |
|---|---|
| Versiones exactas disponibles | **`CorePure64-16.2`** (serie 16.x) y **`CorePure64-17.1`** (serie 17.x) |
| Kernel | `6.12.11-tinycore64` (GCC 14.2.0) → `6.18.35-tinycore64` (GCC 15.2.0) |
| Compresión de payloads | **gzip en todo** (`vmlinuz64` = bzImage con payload gzip; `modules64.gz`, `rootfs64.gz`, `corepure64.gz` = gzip). Ni xz ni zstd. |
| ¿`.config` extraíble del binario? | **No.** `CONFIG_IKCONFIG` está desactivado en ambas releases → `scripts/extract-ikconfig` falla. Se usaron los `.config` **publicados** en `src/kernel/`. |
| Delta de tamaño ISO 16.2 → 17.1 | **+1 859 584 bytes (+7,61 %)** |
| Delta del initrd combinado | **+1 524 091 bytes (+9,04 %)** |
| Dónde está el crecimiento | ~81 % del delta viene de **módulos** (`modules64.gz` +1,51 MB, +11,4 %); el resto del kernel (`vmlinuz64` +0,34 MB). El `rootfs` es prácticamente idéntico (+51 KB). |
| Diagnóstico de latencia | Sin QEMU disponible (ver §10). El incremento de tamaño y de nº de módulos explica de forma plausible el aumento de tiempo de descompresión/carga en tmpfs, pero **no se pudo medir tiempo real**. |
| Modelo volátil | Root vive en **tmpfs RAM**; persistencia **solo** vía `mydata.tgz` (`filetool.sh`) y directorio `tce/` en medio externo. Replicable en Rust sin escribir en `/`. |

**Hallazgo crítico para TinyAlpine:** la release oficial **no usa zstd** y su ZRAM por defecto usa **lz4**, no zstd. Cualquier `.config` propio de TinyAlpine debe sobrescribir esto (`CONFIG_ZRAM_DEF_COMP_ZSTD` / `CONFIG_KERNEL_ZSTD` / `CONFIG_INITRAMFS_COMPRESSION_ZSTD`) para cumplir AGENTS.md §1.3.

**Hallazgo de arquitectura:** Tiny Core carga el **set completo de módulos en RAM** (13–15 MB comprimidos ≈ 14–16 MB en tmpfs al descomprimir solo lo cargado, pero el `.gz` completo ocupa RAM en el initrd). Para el presupuesto de 130 MB, TinyAlpine **no debe embeber el árbol completo de módulos**; debe servirlos como extensiones SquashFS montadas bajo demanda.

---

## 2. Versiones exactas y checksums

Fuente: `http://tinycorelinux.net/<serie>.x/x86_64/release/` (HTTP; el puerto 443 estaba bloqueado en el entorno de auditoría).

| Recurso | v16.2 | v17.1 |
|---|---|---|
| ISO | `CorePure64-16.2.iso` | `CorePure64-17.1.iso` |
| MD5 ISO (publicado y verificado) | `9625854d8ac6156f89e20cfa6d69cc24` | `9e1332dabf3c71435cf5fdf288df81cd` |
| `vmlinuz64` MD5 | `cfbdc3d16276a0baaf01d2a73a739b44` | `80e7f5bf50107dc9965dffbe683f771e` |
| `modules64.gz` MD5 | `343fe1aaf438cc8493bd5b1a5b40227d` | `7a851d49734c64610c373571d4d52811` |
| `rootfs64.gz` MD5 | `6248a15427895b2fe9bcd47670162b2e` | `d02529ab5ef6c9851f0579d698f1352e` |
| Fecha ISO (`Last-Modified`) | 2025-09-29 | 2026-07-16 |
| Fecha build kernel | 2025-01-26 | 2026-06-17 |
| Release kernel (`uname -r`) | `6.12.11-tinycore64` | `6.18.35-tinycore64` |
| Compilador kernel | `gcc 14.2.0` | `gcc 15.2.0` |

> El mirror solo publica una release por serie en el momento de la auditoría (no hay `16.0/16.1` ni `17.0` en `release/`). `*-current.iso` apunta a estas mismas versiones.

---

## 3. Métricas exactas de artefactos (bytes)

Todas las cifras son bytes en disco, obtenidas con `stat -c%s` sobre los archivos descargados y verificados por MD5. Delta = `v17.1 − v16.2`.

| Artefacto | v16.2 (bytes) | v17.1 (bytes) | Δ bytes | Δ % |
|---|---:|---:|---:|---:|
| ISO completa | 24 434 688 | 26 294 272 | **+1 859 584** | **+7,610 %** |
| `vmlinuz64` (bzImage) | 7 160 320 | 7 496 192 | +335 872 | +4,691 % |
| `modules64.gz` | 13 205 442 | 14 713 279 | **+1 507 837** | **+11,418 %** |
| `rootfs64.gz` | 3 668 877 | 3 720 511 | +51 634 | +1,407 % |
| `corepure64.gz` (initrd combinado) | 16 854 643 | 18 378 734 | +1 524 091 | +9,043 % |
| `rootfs` descomprimido (bytes reales) | 9 432 611 | 9 594 398 | +161 787 | +1,715 % |
| `modules` descomprimido (bytes reales) | 13 683 830 | 15 538 201 | +1 854 371 | +13,552 % |

**Balance de la ISO** (`vmlinuz + modules.gz + rootfs.gz` vs ISO):

| Serie | Suma de partes | ISO | Overhead ISO (isolinux/padding) |
|---|---:|---:|---:|
| 16.2 | 24 034 639 | 24 434 688 | 400 049 B (1,64 %) |
| 17.1 | 25 929 982 | 26 294 272 | 364 290 B (1,39 %) |

**El `corepure64.gz` es la concatenación empaquetada de `rootfs64.gz` + `modules64.gz`** (el initrd monolítico que arranca la ISO). Por eso su tamaño ≈ `rootfs.gz + modules.gz` menos compresión conjunta.

### 3.1 Compresión usada (firma mágica)

| Archivo | Magic (hex) | Tipo detectado |
|---|---|---|
| `vmlinuz64` (ambas) | `4d 5a` (MZ/PE stub) | bzImage; payload interno **gzip** (`CONFIG_KERNEL_GZIP=y`) |
| `modules64.gz` (ambas) | `1f 8b 08` | **gzip** |
| `rootfs64.gz` (ambas) | `1f 8b 08` | **gzip** |
| `corepure64.gz` (ambas) | `1f 8b 08` | **gzip** |

`file` reporta además: v16 `vmlinuz64` "syssize 0x6cf20 … 0x6b2d5d bytes gzip compressed"; v17 "syssize 0x72120 … 0x704a51 bytes gzip compressed" (payload del kernel +4,7 %). **No se observa migración a xz/zstd entre 16 y 17.**

---

## 4. Contenido del rootfs y de los módulos

### 4.1 Rootfs (`rootfs64.gz`)

| Métrica | v16.2 | v17.1 |
|---|---:|---:|
| Ficheros | 196 | 196 |
| Directorios | 68 | 68 |
| Tamaño descomprimido (real) | 9 432 611 B | 9 594 398 B |
| Tamaño descomprimido (`file` original) | 9 518 728 B | 9 680 520 B |

**Diff de inventario 16 → 17:** una única diferencia de fichero:
```
< ./usr/lib/libstdc++.so.6.0.33
> ./usr/lib/libstdc++.so.6.0.34
```
El resto del rootfs (busybox, libc glibc 2.x, sudo, scripts de init) es idéntico. Todos los scripts clave tienen **el mismo tamaño**: `tc-config` 18 497 B, `tce-load` 8 402 B, `tce-setup` 4 674 B, `filetool.sh` 9 676 B, `tc-restore.sh` 1 416 B, `init` 492 B. Solo cambia `tc-functions` (7 446 → 8 215 B) por la validación de protocolos de mirror (http/https/ftp) y el chequeo de `ca-certificates`/`openssl` para https.

> Nota GPL/musl: el rootfs oficial usa **glibc** (`lib/libc.so.6`, `ld-linux-x86-64.so.2`) y `libstdc++`. TinyAlpine **no reutiliza** este userland; solo se toma el modelo de arranque.

Los mayores componentes del rootfs v16: `libstdc++.so.6.0.33` (3,07 MB), `libc.so.6` (1,61 MB), `libm.so.6` (797 KB), `busybox` (565 KB).

### 4.2 Módulos (`modules64.gz`)

| Métrica | v16.2 | v17.1 | Δ |
|---|---:|---:|---:|
| Ficheros totales | 899 | 920 | +21 |
| Módulos `*.ko.gz` | **897** | **915** | **+18** |
| Tamaño descomprimido (real) | 13 683 830 B | 15 538 201 B | +1 854 371 B |
| Directorio versión | `lib/modules/6.12.11-tinycore64` | `lib/modules/6.18.35-tinycore64` | — |

Los `.ko` viajan **gzip** aunque `CONFIG_MODULE_COMPRESS` está desactivado: el script de build de Tiny Core los comprime manualmente (`*.ko.gz`).

Mayores módulos (v17, bytes `.ko.gz`):
`mlx5_core` 662 135 · `ice` 392 190 · `cifs` 326 785 · `bnx2x` 326 446 · `mlxsw_spectrum` 301 467 · `f2fs` 254 826 · `qed` 248 414 · `nfp` 242 097. Todos crecieron respecto a v16 (p. ej. `mlx5_core` 585 719 → 662 135, `ice` 356 426 → 392 190).

**Directorios con más módulos y su delta (17−16):** `hid` 120→121, `platform/x86` 58→51, `net/phy` 52→51, `net/usb` 37→37, `mmc/host` 21→22, `crypto` 12→15, `pinctrl/intel` 18→18. Nuevos grupos: `platform/x86/lenovo` (+6, 0→6), `lib/crc` (+3), `net/phy/mediatek` (+2), `net/ethernet/intel/libie` (+2), `net/ovpn` (+1), `drivers/mtd` (+1).

---

## 5. `.config` del kernel

### 5.1 Metodología (importante)

1. `scripts/extract-ikconfig` (descargado de `torvalds/linux`) ejecutado sobre ambos `vmlinuz64`:
   - v16.2 → `Cannot find kernel config.` (exit 1)
   - v17.1 → `Cannot find kernel config.` (exit 1)
2. Búsqueda binaria de marcadores `IKCFG_ST` / `CONFIG_IKCONFIG` en ambos `vmlinuz64`: **ausentes**.
3. Confirmado en los configs publicados: **`# CONFIG_IKCONFIG is not set`** en ambas releases.

**Conclusión:** el `.config` **no está embebido**; no es extraíble del binario. TinyAlpine **debe** activar `CONFIG_IKCONFIG=y` + `CONFIG_IKCONFIG_PROC=y` para auditoría/reproducibilidad (ver §8).

Configs autoritativos usados (publicados por el proyecto):
- v16: `16.x/x86_64/release/src/kernel/config-6.12.11-tinycore64` (8 983 líneas)
- v17: `17.x/x86_64/release/src/kernel/linux-6.18.35/config-6.18.35-tinycore64` (9 182 líneas)

### 5.2 Totales de símbolos

| Serie | `=y` | `=m` | `is not set` | líneas `CONFIG_…=` |
|---|---:|---:|---:|---:|
| 16.2 | 2 335 | 2 760 | 2 061 | 5 257 |
| 17.1 | 2 399 | 2 773 | 2 159 | 5 334 |

### 5.3 Diferencias 16 → 17

| Cambio | Nº de símbolos |
|---|---:|
| `=y` añadidos en 17 | **126** |
| `=y` eliminados en 17 | **62** |
| `=m` añadidos en 17 | **60** |
| `=m` eliminados en 17 | **47** |

Listas completas generadas por `kernel/compare-kernel-configs.sh` en `<scratch>/config-diff/`.

**Ejemplos de `=y` añadidos en 17** (mayormente plumbing interno de 6.18, seguridad y aceleradores CPU): `CONFIG_ACPI_EC`, `CONFIG_ACPI_MRRM`, `CONFIG_HARDENED_USERCOPY_DEFAULT_ON`, `CONFIG_CRC_OPTIMIZATIONS`, `CONFIG_CRC32_ARCH`, `CONFIG_ARCH_SUPPORTS_CFI`, `CONFIG_DRM_CLIENT`, `CONFIG_DRM_CLIENT_DEFAULT_FBDEV`, `CONFIG_FUSE_IO_URING`, `CONFIG_ALIENWARE_WMI_LEGACY/WMAX`, `CONFIG_AMD_NODE`, `CONFIG_ARCH_HAS_EXECMEM_ROX`, `CONFIG_FUTEX_PRIVATE_HASH`.

**Ejemplos de `=y` eliminados en 17:** `CONFIG_CDROM_PKTCDVD`, `CONFIG_CRYPTO_CRC32C_INTEL`, `CONFIG_CRYPTO_CRCT10DIF`, `CONFIG_IP_NF_FILTER`, `CONFIG_IP_NF_IPTABLES_LEGACY`, `CONFIG_REISERFS_PROC_INFO`, `CONFIG_VFIO_PCI_MMAP`, `CONFIG_X86_64_SMP` (reemplazado por símbolos de arquitectura equivalentes), `CONFIG_ATH9K_AHB`, `CONFIG_MDIO_DEVICE/DEVRES`.

### 5.4 Opciones relevantes para el modelo volátil (idénticas salvo donde se indica)

| Símbolo | v16 | v17 | Comentario TinyAlpine |
|---|---|---|---|
| `CONFIG_KERNEL_GZIP` | `=y` | `=y` | Payload bzImage en gzip. Cambiar a zstd. |
| `CONFIG_RD_GZIP/XZ/LZO/LZ4/ZSTD` | `=y` (todas) | `=y` (todas) | **ya soporta zstd en initrd**, solo falta usarlo |
| `CONFIG_ZRAM` | `=y` | `=y` | correcto |
| `CONFIG_ZRAM_BACKEND_LZ4/LZ4HC/ZSTD` | `=y` | `=y` | zstd backend presente |
| `CONFIG_ZRAM_DEF_COMP` | `"lz4"` | `"lz4"` | **debe ser `"zstd"`** |
| `CONFIG_ZRAM_WRITEBACK` | `=y` | `=y` | ok |
| `CONFIG_ZSMALLOC` | `=y` | `=y` | ok |
| `CONFIG_SQUASHFS` | `=m` | `=m` | ok (módulo) |
| `CONFIG_SQUASHFS_ZSTD` | `=y` | `=y` | ok |
| `CONFIG_OVERLAY_FS` | `=m` | `=m` | ok |
| `CONFIG_BLK_DEV_LOOP` | `=m` | `=m` | ok (módulo; en TinyAlpine conviene `=y`) |
| `CONFIG_TMPFS` / `CONFIG_TMPFS_XATTR` | `=y` | `=y` | ok |
| `CONFIG_IKCONFIG` | not set | not set | **activar** en TinyAlpine |
| `CONFIG_MODULE_COMPRESS` | not set | not set | `.ko.gz` comprimidos a mano por el build |
| `CONFIG_CC_OPTIMIZE_FOR_*` | (perf) | (perf) | cambiar a `_SIZE` |

---

## 6. Diagnóstico del incremento de tamaño y latencia v16 → v17

**Reparto del +1 859 584 B de la ISO:**

1. `modules64.gz` aporta **+1 507 837 B (81,1 % del delta)**. Causa: kernel 6.12→6.18 añade drivers (Lenovo WMI, MediaTek PHY, libie/libeth, ovpn, mtd) y todos los módulos existentes crecen ~10–15 % por cambios de ABI/inlining y por `gcc 15.2`.
2. `vmlinuz64` aporta **+335 872 B (18,1 %)** (texto del kernel mayor; payload gzip syssize 0x6cf20→0x72120).
3. `rootfs64.gz` aporta **+51 634 B (2,8 %)**, explicado casi por completo por `libstdc++.so.6.0.33→6.0.34` y `tc-functions`.

**Latencia:** sin QEMU (ver §10) no hay medida de tiempo real. Los proxies objetivos que sí se midieron y que predicen mayor tiempo de arranque son, en orden de impacto:

- **Más bytes a descomprimir a gzip** en el initrd: `corepure64.gz` +9,0 % → más trabajo del descompresor del kernel antes de `/init`.
- **Más bytes copiados a tmpfs** (rootfs+modules residentes): +2,0 MB en RAM → más presión de memoria y potencial zram swap temprano.
- **Más módulos en `depmod`/`udev`**: +18 `.ko` y nuevos subsistemas → más escaneo de coldplug.
- **`tc-functions` más grande** (validación de mirror https): coste despreciable (~0,8 KB).

Esto es coherente con los reportes de la comunidad (p. ej. "Locos por Linux") de un arranque/uso algo más lento en 17, pero **la cifra de segundos queda pendiente de medición en un host con QEMU** (§10).

---

## 7. Ciclo exacto de arranque (modelo volátil a replicar en Rust)

Extraído y verificado leyendo los scripts del `rootfs64.gz` extraído (idénticos entre 16.2 y 17.1 salvo `tc-functions`).

```
[bootloader isolinux/grub]
  kernel /boot/vmlinuz64 ; initrd /boot/corepure64.gz   (append loglevel=3)
      │
      ▼
[Kernel] descomprime bzImage (gzip) y monta initramfs = corepure64.gz
         (cpio.gz monolítico = rootfs + modules) en tmpfs raíz
      │
      ▼
[/init  (shell script, PID 1 provisional)]
  1. mount proc
  2. si cmdline contiene "multivt"  -> habilita tty2..tty6 en /etc/inittab
  3. si NO contiene "noembed":
        inodes = MemFree_kB / 3
        mount / -o remount,size=90%,nr_inodes=$inodes   <-- root = tmpfs 90% RAM
        exec /sbin/init
     (noembed: copia rootfs a /mnt tmpfs y switch_root; modo rescue)
      │
      ▼
[/sbin/init -> busybox init]  lee /etc/inittab
  ::sysinit:/etc/init.d/rcS
  tty1::respawn:/sbin/getty -nl /sbin/autologin 38400 tty1
      │
      ▼
[/etc/init.d/rcS]
  mount /proc ; mount -o remount,rw / ; mount -a (/etc/fstab) ; clear
  /etc/init.d/tc-config
      │
      ▼
[/etc/init.d/tc-config]  (18 497 B; parser de /proc/cmdline + orquestador)
  - parsea cmdline: waitusb=, tce=, lst=, restore=, protect, nozswap, noswap,
    nofstab, nodhcp, norestore, desktop=, keymap=, host=, ...
  - arranca udevd ; udevadm trigger --action=add
  - ZRAM: si no "nozswap":  disksize = MemFree/4 ; mkswap /dev/zram0 ; swapon
          (=> swap comprimido en RAM desde arranque temprano)
  - rebuildfstab (en background) ; escaneo de particiones
  - carga módulos, hostname, teclado, red (DHCP salvo nodhcp)
  - /usr/bin/tce-setup "booting"      (carga extensiones OnBoot)
  - /etc/init.d/tc-restore.sh "$TCEDIR"  (restaura mydata.tgz vía filetool.sh -r)
  - ejecuta bootsync.sh / bootlocal.sh si existen
      │
      ▼
[/usr/bin/tce-setup "booting"]
  - resuelve TCEDIR (tce=, autoscan, /tmp/builtin, CDE)
  - process_gz: *.gz en tce -> zcat | cpio -idmu  (=copia a RAM, "builtin")
  - process onboot.lst -> su tc -c "tce-load -i -b -t <tce> <apps...>"
  - depmod -a ; udevadm trigger ; ldconfig ; ejecuta scripts tce.installed
      │
      ▼
[/usr/bin/tce-load -i -b]
  - resuelve dependencias (.dep recursivo)
  - para cada .tcz: mount -t squashfs -o loop,ro en /tmp/tcloop/<app>
       y luego `cp -ais /tmp/tcloop/<app>/* /`  (sobreescribe en RAM)
       (o "copyInstall" si copy2fs.flg: monta en /mnt/test y copia)
  - marca instalado en /usr/local/tce.installed ; ejecuta su script
      │
      ▼
[prompt] getty/autologin -> shell (usuario tc)
```

**Persistencia (único punto de escritura a disco):**
- `filetool.sh -b` (al apagar, vía `rc.shutdown`) empaqueta `$HOME` + ficheros de `.filetool.lst` en `mydata.tgz` sobre el `tce/` externo.
- `filetool.sh -r` (en `tc-restore.sh`, al arrancar) descomprime `mydata.tgz` sobre el tmpfs.
- `-s` = modo "safe" (blowfish `.bfe`); `tce-load -w` cachea `.tcz` en `tce/optional`.

**Implicaciones para el init en Rust (`core-rs`):**
1. `/` es **tmpfs dimensionado a ~90 % de RAM**; el init Rust debe decidir tamaño/inodes sin `awk`/`busybox`.
2. ZRAM (`zstd`) debe activarse **antes** de cargar userland pesado (sustituye el `lz4` de TinyCore por `zstd`, cumpliendo AGENTS §1.3).
3. Las extensiones **no se copian** a `/` en TinyAlpine (AGENTS §1.3 prohíbe descomprimir `.apk` en tmpfs): en lugar de `cp -ais`, montar SquashFS + `overlayfs` de solo lectura.
4. Persistencia explícita y único write-path al disco: replicar `filetool.sh` (backup/restore de una lista blanca) en `tiny-persist`.
5. El orden `udev → zram → red → extensiones → restore` debe preservarse para no romper dependencias de módulos.

---

## 8. Propuesta de `.config` base mínimo (presupuesto ≤130 MB RAM)

> Los valores siguientes son **opciones concretas** recomendadas, no un `.config` completo (imposible sin compilar en 2 GB/2 cores). La estrategia es partir de `make tinyconfig` + añadir lo listado. El ahorro exacto debe validarse con `make -j2` en un host con más RAM.

### 8.1 Principios

- Kernel **sin árbol completo de módulos embebido**: initramfs mínimo (~2–3 MB) y módulos de hardware como extensiones SquashFS bajo demanda.
- Compresión **zstd** en payload, initramfs y ZRAM (hoy TinyCore usa gzip + lz4).
- `CONFIG_IKCONFIG=y` para auditabilidad (`/proc/config.gz`).
- `CONFIG_CC_OPTIMIZE_FOR_SIZE=y`, sin debug/ftrace/kprobes.
- Mantener `virtio-*` + `simpledrm` + AHCI/NVMe/USB-storage para arrancar en QEMU y en hardware modesto.

### 8.2 Opciones recomendadas (`=y` salvo indicación)

| Área | Opciones | Motivo |
|---|---|---|
| **Base/tamaño** | `CONFIG_CC_OPTIMIZE_FOR_SIZE=y`, `# CONFIG_DEBUG_INFO`, `# CONFIG_KALLSYMS_ALL`, `# CONFIG_FTRACE`, `# CONFIG_KPROBES`, `# CONFIG_BPF_SYSCALL` (si no se usa), `# CONFIG_STACKTRACE` | reducir texto/datos del kernel |
| **Auditoría** | `CONFIG_IKCONFIG=y`, `CONFIG_IKCONFIG_PROC=y` | `/proc/config.gz` reproducible |
| **Compresión kernel** | `CONFIG_KERNEL_ZSTD=y` (en lugar de `KERNEL_GZIP`) | bzImage más pequeño; descompresión rápida |
| **Initramfs** | `CONFIG_RD_ZSTD=y`, `CONFIG_INITRAMFS_COMPRESSION_ZSTD=y`, `# CONFIG_RD_GZIP/XZ/LZO/LZ4` (solo zstd) | initrd zstd |
| **Memoria virtual** | `CONFIG_SWAP=y`, `CONFIG_ZRAM=y`, `CONFIG_ZSMALLOC=y`, `CONFIG_ZRAM_BACKEND_ZSTD=y`, `CONFIG_ZRAM_DEF_COMP="zstd"`, `# CONFIG_ZRAM_BACKEND_LZ4/LZ4HC`, `CONFIG_ZRAM_WRITEBACK=y` | **ZRAM zstd obligatorio** |
| **FS volátil** | `CONFIG_TMPFS=y`, `CONFIG_TMPFS_XATTR=y`, `CONFIG_TMPFS_POSIX_ACL=y`, `CONFIG_DEVTMPFS=y`, `CONFIG_DEVTMPFS_MOUNT=y`, `CONFIG_BLK_DEV_INITRD=y` | root en RAM + `/dev` |
| **FS extensiones** | `CONFIG_SQUASHFS=y` (o `=m`), `CONFIG_SQUASHFS_ZSTD=y`, `CONFIG_SQUASHFS_XZ=y`, `CONFIG_OVERLAY_FS=y`, `CONFIG_BLK_DEV_LOOP=y` | SquashFS+overlay+loop (AGENTS §1.3) |
| **FS persistencia** | `CONFIG_EXT4_FS=y`, `CONFIG_EXT4_FS_POSIX_ACL=y`, `CONFIG_ISO9660_FS=m`, `CONFIG_VFAT_FS=m` | persistencia/USB/EFI |
| **Consola/EFI** | `CONFIG_EFI=y`, `CONFIG_EFI_STUB=y`, `CONFIG_DRM=y`, `CONFIG_DRM_SIMPLEDRM=y`, `CONFIG_FB_EFI=y`, `CONFIG_FRAMEBUFFER_CONSOLE=y` | BIOS+UEFI híbrido, Wayland/KMS |
| **GPU mínima** | `CONFIG_DRM_VIRTIO_GPU=m` (QEMU), `CONFIG_DRM_I915=m` (Intel) según target; `# CONFIG_DRM_AMDGPU` si no se necesita | MangoWC vía DRM/KMS, sin bloat |
| **Entrada** | `CONFIG_INPUT_EVDEV=y`, `CONFIG_USB_HID=m`, `CONFIG_HID_GENERIC=m`, `CONFIG_USB_XHCI_HCD=m`, `CONFIG_USB_EHCI_HCD=m` | teclado/ratón en HW real |
| **Almacenamiento** | `CONFIG_ATA=m`, `CONFIG_SATA_AHCI=m`, `CONFIG_BLK_DEV_NVME=m`, `CONFIG_USB_STORAGE=m` | discos/USB |
| **Red** | `CONFIG_NET=y`, `CONFIG_INET=y`, `CONFIG_UNIX=y`, `CONFIG_PACKET=y`, `CONFIG_VIRTIO_NET=m`, `CONFIG_E1000=m`, `CONFIG_R8169=m` (según HW), `# CONFIG_IPV6` (opcional) | red mínima; IPv6 desactivable |
| **Scheduler** | `CONFIG_SMP=y`, `CONFIG_HZ_250=y`, `CONFIG_PREEMPT_VOLUNTARY=y`, `CONFIG_SLUB=y`, `CONFIG_SLAB_MERGE_DEFAULT=y` | 2 núcleos, baja latencia sin overkill |
| **Endurecimiento barato** | `CONFIG_HARDENED_USERCOPY=y`, `CONFIG_RANDOMIZE_BASE=y`, `CONFIG_STRICT_KERNEL_RWX=y` | seguridad sin coste de RAM relevante |

### 8.3 Opciones a **desactivar** explícitamente (ahorro)

`# CONFIG_SOUND`, `# CONFIG_BT`, `# CONFIG_WLAN`, `# CONFIG_CFG80211`, `# CONFIG_MAC80211`, `# CONFIG_KVM`, `# CONFIG_XEN`, `# CONFIG_HYPERV`, `# CONFIG_MD`/RAID, `# CONFIG_DM_*` innecesarios, `# CONFIG_NETFILTER` (si no hay firewall), la mayor parte de `drivers/net/ethernet/*`, `# CONFIG_DRM_AMDGPU`, `# CONFIG_DRM_NOUVEAU`, `# CONFIG_FB_*` legados, `# CONFIG_DEBUG_KERNEL`, `# CONFIG_DEBUG_INFO*`, `# CONFIG_FUNCTION_TRACER`, `# CONFIG_MODULE_SIG`, `# CONFIG_TRANSPARENT_HUGEPAGE` (usar `madvise`).

### 8.4 Presupuesto de RAM estimado (reposo, objetivo ≤130 MB)

| Componente | Estimación |
|---|---|
| Kernel residente (texto+datos, sin debug) | ~18–24 MB |
| Initramfs mínimo (rootfs Rust estático + busybox mínimo) | ~3–5 MB |
| ZRAM (metadatos + compresión zstd de swap) | ~variable, <10 MB |
| MangoWC + launcher + panel + daemons base (Rust/musl) | ~30–50 MB |
| Extensiones montadas (SquashFS, no copiadas) | ~10–25 MB (según apps) |
| Margen tmpfs/usuario | resto hasta 130 MB |
| **Total objetivo** | **≤130 MB** |

> **Alerta de presupuesto:** embeber el `modules64.gz` completo de TinyCore (13–15 MB comprimidos, ~15 MB en tmpfs) consumiría directamente más de 10 % del presupuesto y crecería con cada release. TinyAlpine debe **servir módulos como SquashFS** igual que las `.apk`.

---

## 9. Reproducibilidad — scripts entregados

En `kernel/` (todos con `SPDX-License-Identifier: GPL-3.0-or-later`):

| Script | Función |
|---|---|
| `audit-tinycore.sh [SCRATCH]` | Descarga ISOs + `distribution_files`, verifica MD5, extrae el ISO, mide bytes, detecta compresión por firma mágica, cuenta ficheros/módulos. Default `SCRATCH=/tmp/opencode/tinycore-audit`. |
| `compare-kernel-configs.sh [SCRATCH]` | Descarga los `.config` publicados, demuestra que `IKCONFIG` no está embebido, y genera diffs `=y`/`=m` en `<SCRATCH>/config-diff/`. |
| `extract-iso.py <iso> <outdir>` | Extractor ISO9660+RockRidge sin root (usa `pycdlib`), evita `mount -o loop`. |

Ejemplo de ejecución completa:
```bash
mkdir -p /tmp/opencode/tinycore-audit
python3 -m venv /tmp/opencode/tinycore-audit/venv
/tmp/opencode/tinycore-audit/venv/bin/pip install pycdlib
PYTHON=/tmp/opencode/tinycore-audit/venv/bin/python ./kernel/audit-tinycore.sh
./kernel/compare-kernel-configs.sh
```

Los binarios (ISOs, `vmlinuz64`, `*.gz`) **nunca** se commitean: solo van a `/tmp/opencode/tinycore-audit`.

---

## 10. Limitaciones encontradas

1. **Sin QEMU:** `qemu-system-x86_64`/`qemu-system-x86` **no están instalados** en el entorno (existe `/dev/kvm`, pero falta el binario). No se pudieron medir **tiempos de arranque hasta prompt**. Se sustituyó por métricas de tamaño/compresión/nº de módulos (§6). Queda como tarea pendiente en un host con QEMU (`scripts/qemu-test` del Sprint 1) medir `t_poweron → login` para ambas ISOs con `-m 512`.
2. **HTTPS a `tinycorelinux.net` bloqueado** (puerto 443 sin ruta); se usó **HTTP** (puerto 80) al mismo mirror. Los MD5 publicados se verificaron y coinciden, por lo que la integridad está garantizada.
3. **`binwalk`/`xxd`/`7z`/`isoinfo` ausentes:** la detección de compresión se hizo con firma mágica vía `od` y `file`; la extracción ISO con `pycdlib` en un venv.
4. **`extract-ikconfig` inaplicable:** `CONFIG_IKCONFIG` está desactivado en v16.2 y v17.1 (probado con el script oficial y con búsqueda de marcadores). Se usaron los `.config` **publicados** en `src/kernel/` como fuente autoritativa.
5. **cpio sin root:** no se crean nodos de dispositivo (`mknod` denegado); no afecta a conteos ni tamaños de ficheros regulares.
6. **No se compiló kernel:** respetando la restricción de máquina modesta (2 GB, 2 cores). La propuesta de `.config` (§8) es de opciones concretas, pero el tamaño/ahorro final requiere un build validado en CI.

---

## 11. Anexos

- Diferencias completas de símbolos: `<SCRATCH>/config-diff/{enabled,modular}.{added,removed}-in-17` (generadas por `compare-kernel-configs.sh`).
- Inventarios rootfs/módulos extraídos: `<SCRATCH>/series16|17/{rootfs,modules}`.
- Configs publicados verificados: `<SCRATCH>/config16.published`, `<SCRATCH>/config17.published`.
