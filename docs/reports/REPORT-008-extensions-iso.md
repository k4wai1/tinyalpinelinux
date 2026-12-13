<!-- SPDX-License-Identifier: GPL-2.0-only -->
# REPORT-008 — Extensiones SquashFS e ISO híbrida BIOS/UEFI

- **Rama:** `feat/extensions-and-iso`
- **Dominios:** D (`extensions/`) y E (`iso-builder/`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `main` @ `f0c42a4`
- **Estado:** recetas, `build-iso.sh` y documentación entregados. Imágenes
  Docker y OpenCode construidas de extremo a extremo; ISO validada con
  kernel/root sintéticos en contenedor Alpine. Rust validado estáticamente
  (sin build completo por presupuesto de disco del host).

---

## 1. Resumen ejecutivo

Sprint 2 añade tres recetas de extensión y un ensamblador de ISO:

1. `extensions/rust-toolchain/` — toolchain oficial Rust 1.100.1 para
   `x86_64-unknown-linux-musl` + gcc/musl-dev de Alpine v3.22.
2. `extensions/docker/` — Docker 28.3.3 con **activación perezosa** mediante un
   supervisor C estático de ~20 KiB; dockerd no existe en reposo.
3. `extensions/opencode/` — binario musl pinneado de OpenCode 2.5.1 + bundle de
   CAs.
4. `iso-builder/` — ISO híbrida BIOS/UEFI: isolinux (El Torito BIOS), GRUB EFI
   en imagen FAT, MBR isohybrid y GPT, initramfs zstd con el init de core-rs.

Todas las recetas fijan versión y SHA-256, extraen los `.apk` como tarballs (sin
ejecutar scripts), fallan cerrado ante cualquier discrepancia y escriben un
manifiesto + `.sha256` junto a cada imagen. Nada se instala en el host ni se
versiona ningún artefacto.

Validación real realizada en este host:

| Elemento | Resultado |
|---|---|
| Extensión Docker completa (Alpine 3.22, contenedor) | **71,843,840 B**, SHA-256 `9cd952cb…6143a` |
| Extensión OpenCode completa (Alpine 3.22, contenedor) | **124,370,944 B**, SHA-256 `a67efd6d…5bfe7c` |
| ISO sintética modo embebido | 8,388,608 B, dos entradas El Torito (BIOS+UEFI), MBR `55AA` |
| ISO sintética modo medio (`--medium`) | 9,437,184 B, ISO9660 + `/ext` en el medio |
| Reproducibilidad ISO | mismo SHA-256 en dos ejecuciones consecutivas |
| Pruebas negativas | ISO9660=m, SquashFS inválido, kernel sin `55AA`, herramienta ausente |

Rust no se empaquetó completo aquí: `/tmp` dispone de ~386 MB y la descarga +
staging + imagen superan ese presupuesto. Se validaron manifiestos, URLs,
hashes y rutas (`--check`), según §6.

---

## 2. Entorno real de trabajo (evidencia)

Host de desarrollo (sin instalaciones ni `sudo`):

| Herramienta | Estado |
|---|---|
| `docker` | presente y funcional |
| `grub-mkimage` | presente |
| `busybox`, `zstd`, `cpio`, `gcc`, `make` | presentes |
| `mksquashfs` | **ausente** |
| `xorriso` | **ausente** |
| `syslinux` / `isohybrid` | **ausentes** |
| `mtools`, `mkfs.fat` | **ausentes** |
| `qemu-system-x86_64` | **ausente** |
| `rustc` / `cargo` / target musl | **ausentes** |
| espacio libre en `/tmp` | ~386 MB (`tmpfs`) |

Por ello la validación pesada se ejecutó en un contenedor efímero
`alpine:3.22` con:

```sh
apk add --no-cache bash xorriso syslinux grub grub-efi mtools dosfstools \
  squashfs-tools cpio zstd file binutils coreutils
```

Rutas relevantes del contenedor: `/usr/share/syslinux/{isohdpfx.bin,isolinux.bin,ldlinux.c32}`,
`/usr/lib/grub/x86_64-efi`, `/sbin/mkfs.fat`.

---

## 3. Archivos entregados

```text
extensions/
├── README.md
├── lib/common.sh                       # helpers: fetch/verify/apk/mksquashfs
├── rust-toolchain/
│   ├── README.md
│   ├── manifest.env                    # versiones + SHA-256 upstream
│   ├── packages.txt                    # 29 .apk Alpine pinneados
│   └── build-rust-toolchain.sh
├── docker/
│   ├── README.md
│   ├── manifest.env
│   ├── packages.txt                    # 12 .apk Alpine pinneados
│   ├── build-docker.sh
│   ├── supervisor/tiny-docker-activate.c
│   └── rootfs/
│       ├── etc/local.d/50-docker-activate.start
│       ├── etc/tinyalpine/extensions/docker.env
│       └── usr/lib/tinyalpine/extensions/docker/activate.sh
└── opencode/
    ├── README.md
    ├── manifest.env
    ├── packages.txt                    # ca-certificates-bundle
    └── build-opencode.sh

iso-builder/
├── README.md
├── build-iso.sh
├── build-initramfs.sh
└── initramfs/init-media.sh

README.md                               # raíz del proyecto
docs/reports/REPORT-008-extensions-iso.md
```

Todos los scripts y configuraciones nuevos llevan
`SPDX-License-Identifier: GPL-2.0-only`. No se tocó `assets/`, `core-rs/`,
`kernel/`, `desktop/` ni el repositorio padre.

---

## 4. Extensiones SquashFS

### 4.1 Modelo común (`extensions/lib/common.sh`)

- `ta_fetch`: descarga a `.part`, valida SHA-256 y solo entonces renombra.
- `ta_extract_apk`: `tar -xzf` del `.apk` con `--exclude='.SIGN.*'` y
  `--exclude='.PKGINFO'`; **nunca** ejecuta scripts de instalación.
- `ta_mksquashfs`: `-noappend -comp zstd -Xcompression-level 19 -b 131072
  -all-root -no-xattrs -processors 1 -mkfs-time/-all-time $SOURCE_DATE_EPOCH`.
- `ta_check_sqfs`: exige el magic `hsqs` (`68737173`).
- `ta_enforce_budget`: imprime tamaño real y aborta si supera el tope duro.
- `ta_write_manifest`: manifiesto con tamaño, SHA-256 y versión de mksquashfs.

`SOURCE_DATE_EPOCH` por defecto es `1735689600` (2025-01-01 UTC) y se exporta,
de modo que también lo consumen `xorriso` y `grub-mkstandalone`.

### 4.2 Rust toolchain

Pins oficiales (static.rust-lang.org):

| Componente | SHA-256 |
|---|---|
| `rustc-1.100.1-x86_64-unknown-linux-musl.tar.xz` | `9fd334daa13e6c7a12ca0dd7ebeb5a10a4001c0969ce82be01cbc46de8d834f1` |
| `cargo-1.100.1-x86_64-unknown-linux-musl.tar.xz` | `251a031c09809386cf277b11d496006e661c438c2345f8663e17739b5c95966f` |
| `rust-std-1.100.1-x86_64-unknown-linux-musl.tar.xz` | `077a34ee391534782ff4b33e7d47f9517f694b92ae7c60e2a8526cce043da8ad` |

Decisión: se usa la distribución oficial para el triple exacto
`x86_64-unknown-linux-musl`, no el paquete `rust` de Alpine (que produce
`x86_64-alpine-linux-musl`). Se añaden 29 `.apk` pinneados de Alpine v3.22
(`gcc`, `binutils`, `musl-dev`, `make`, `pkgconf`, `openssl-dev`, cabeceras y
runtime) para poder enlazar crates nativos. Cada `.apk` se verifica por SHA-256
y se extrae sin scripts.

El instalador oficial (`install.sh --prefix=/usr --disable-ldconfig`) se ejecuta
con `DESTDIR` apuntando al staging; nunca al host. La receta comprueba que
`rustc` anuncie el target y aborta si el binario resultante no es coherente.

### 4.3 Docker perezoso

Paquetes pinneados (12): `docker-engine 28.3.3-r5`, `docker-cli 28.3.3-r5`,
`docker-cli-buildx 0.24.0-r5`, `containerd 2.1.5-r2`, `runc 1.3.7-r0`,
`tini-static 0.19.0-r3`, `iptables 1.8.11-r1`, `libmnl`, `libnftnl`,
`libxtables`, `libseccomp` y `ca-certificates-bundle 20261020-r0` (se prefiere
el bundle ya generado; no se ejecuta `update-ca-certificates`).

Mecanismo (`supervisor/tiny-docker-activate.c`, C estático ~20 KiB):

```text
boot → activate.sh → supervisor (bind /run/docker.sock, bloquea en accept)
cliente → connect(/run/docker.sock)
        → unlink del socket
        → fork/exec dockerd --host=unix:///run/docker.sock (detached)
        → espera a que dockerd acepte (poll, timeout 30 s)
        → relay bidireccional del primer cliente
        → sale; el socket queda servido por dockerd
```

- `flock` evita dos activadores simultáneos.
- Un cliente posterior conecta directo a dockerd.
- En reposo no hay `dockerd` ni `containerd`: solo el supervisor (<1 MiB RSS).
- `--iptables=false` es el valor por defecto porque el kernel de REPORT-003 no
  habilita netfilter/nftables para Docker.

Límites documentados: ventana de carrera de <2 s durante la activación
(`ENOENT` posible para clientes concurrentes), no es socket activation de
systemd (dockerd no hereda el descriptor), no hay reinicio automático si
dockerd muere, y el socket es equivalente a root.

**Build real:** imagen 71,843,840 B (68.5 MiB), SHA-256
`9cd952cb01bfed9095b514b13ba24595c22314b7361bd23d44a9c6db5bb6143a`.
El script habría abortado si el supervisor tuviera `NEEDED` o strings de glibc.

### 4.4 OpenCode

Pin: `opencode-linux-x64-musl.tar.gz` v2.5.1, 133,692,939 B, SHA-256
`f63eb18f629813fa5a79585c054964bbb85d28423a70ca2602d1949b43c16ed2`.
Se descarga además `SHA256SUMS` (SHA-256 pinneado) y se exige que el archivo
aparezca listado con el mismo digest. El binario upstream resultó ser **musl
dinámico** (`interpreter /lib/ld-musl-x86_64.so.1`, 273,118,632 B), no estático:
la receta acepta únicamente intérpretes cuya ruta contenga `ld-musl` y aborta
ante glibc. El loader lo aporta el userland base Alpine/musl; se documenta como
dependencia. Se empaqueta `ca-certificates-bundle` de Alpine v3.22 para TLS.

**Build real:** 124,370,944 B (118.6 MiB), SHA-256
`a67efd6de5dc32e216f757b265d2bed497cfb13554fb92f95f17ced0425bfe7c`;
`opencode --version` devuelve `opencode v2.5.1`. El archivo upstream no incluye
LICENSE, por lo que la receta avisa y empaqueta solo el binario.

---

## 5. Constructor de ISO (`iso-builder/`)

### 5.1 Flujo

```text
bzImage ─┐
init ────┼─► build-initramfs.sh ─► initramfs.cpio.zst (zstd)
busybox ─┘        ▲
root.sqfs ────────┘ (+ extensiones)

isolinux.bin + ldlinux.c32 + isohdpfx.bin
GRUB EFI standalone ─► FAT image (EFI/BOOT/BOOTX64.EFI)
                       └─► xorriso -as mkisofs
                            -isohybrid-mbr
                            El Torito BIOS (isolinux)
                            El Torito UEFI (efi.img)
                            -isohybrid-gpt-basdat
```

### 5.2 Modos de extensión

- **Embebido (defecto):** las imágenes se copian a `/ext` dentro del initramfs;
  el init de core-rs las monta sin cambios. Tope por defecto 128 MiB
  (`--allow-large-embed` lo eleva). Consume RAM proporcional al tamaño
  descomprimido del cpio.
- **Medio (`--medium`):** las imágenes quedan en `/ext` del ISO; un pre-init
  (`initramfs/init-media.sh`) monta el medio ISO9660, hace bind de
  `/media/ext` a `/ext` y ejecuta el init de core-rs. Requiere
  `CONFIG_ISO9660_FS=y` (o el módulo dentro del initramfs). REPORT-003
  compila ISO9660 como `=m`, por lo que hoy el modo por defecto es el embebido.

### 5.3 Comprobaciones fail-closed

1. Kernel: `55AA` en 510 y `HdrS` (`48647253`) en 0x202.
2. `init`: ELF 64-bit x86-64 ejecutable.
3. Busybox ejecutable en el host de build.
4. Magic SquashFS `hsqs` en root y cada extensión.
5. Invariantes de config (si se pasa `--kernel-config`): `SQUASHFS`,
   `OVERLAY_FS`, `BLK_DEV_LOOP`, `ZRAM`, `RD_ZSTD`, `TMPFS`, `DEVTMPFS`.
6. Initramfs zstd (`28 B5 2F FD`) y listado con `init`, `bin/busybox` y las
   imágenes esperadas.
7. GRUB EFI es `MZ`; la FAT contiene `EFI/BOOT/BOOTX64.EFI` (`mdir`).
8. ISO: firma `CD001` en 0x8001, MBR `55AA` y **dos** entradas El Torito
   (BIOS + UEFI). Cualquier fallo aborta.
9. Salida: `.iso`, `.iso.sha256` y `.manifest.txt` con hashes de todas las
   entradas, cmdline y versiones de herramientas.

### 5.4 Línea de comandos generada

```text
console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 \
tinyalpine.ext=/ext/root.sqfs [tinyalpine.ext=/ext/<extra>.sqfs ...]
```

`zswap.enabled=0` evita duplicar la compresión: ZRAM+zstd lo configura el init
de core-rs en arranque temprano.

---

## 6. Validación ejecutada

### 6.1 Docker, build completo

```sh
docker run --rm -v "$PWD:/src:ro" -w /src alpine:3.22 sh -c '
  apk add --no-cache bash curl squashfs-tools gcc musl-dev file &&
  TINYALPINE_EXT_SCRATCH=/scratch TINYALPINE_EXT_OUT=/out \
    bash extensions/docker/build-docker.sh'
```

Resultado: descarga y verificación de los 12 `.apk`, compilación estática del
supervisor, extracción sin scripts y SquashFS zstd. Salida:

```text
sqfs_bytes  71843840
sha256      9cd952cb01bfed9095b514b13ba24595c22314b7361bd23d44a9c6db5bb6143a
compression zstd -Xcompression-level 19
```

### 6.2 OpenCode, build completo

También en `alpine:3.22` con `bash curl squashfs-tools binutils file`:

```sh
TINYALPINE_EXT_SCRATCH=/oc TINYALPINE_EXT_OUT=/oc-out \
  bash extensions/opencode/build-opencode.sh
```

- Archivo: 133,692,939 B, SHA-256 verificado
  `f63eb18f629813fa5a79585c054964bbb85d28423a70ca2602d1949b43c16ed2`.
- `SHA256SUMS` verificado y contiene ese digest; `ca-certificates-bundle`
  verificado por SHA-256.
- Binario extraído: 273,118,632 B, intérprete musl; `opencode --version` →
  `opencode v2.5.1`.
- Imagen: **124,370,944 B**, SHA-256
  `a67efd6de5dc32e216f757b265d2bed497cfb13554fb92f95f17ced0425bfe7c`.

### 6.3 ISO, extremo a extremo con entradas sintéticas

Se generaron un `bzImage` sintético de 1 MiB (con `55AA`+`HdrS`), un root
SquashFS de 479,232 B y una extensión extra de 479,232 B; `init` y `busybox`
fueron el busybox musl de Alpine (dinámico, con su loader copiado). Se
ejecutaron ambos modos:

```text
embedded: initramfs 1,281,118 B → ISO 8,388,608 B
          sha256 19efd8deef125c5d999e87a63c36a0194748a7ee052ae94af2ebc41a5783206c
medium:   initramfs   836,979 B → ISO 9,437,184 B
          sha256 d1257c80509b93422896412b0724efdd045daf307975046408801c42c26fe5db
```

Verificación con `xorriso -report_el_torito plain`:

```text
El Torito boot img : 1  BIOS  y  none  4      /isolinux/isolinux.bin
El Torito boot img : 2  UEFI  y  none  10240  /boot/efi.img
```

`file(1)`: `ISO 9660 CD-ROM filesystem data (DOS/MBR boot sector) 'TINYALPINE'
(bootable)`. `fdisk -l` muestra la partición GPT `ef` para la imagen EFI.

**Reproducibilidad:** dos ejecuciones consecutivas con las mismas entradas
produjeron exactamente los mismos SHA-256 en ambos modos. También se probó
`--root-dir` (rootdir sintético con `/sbin/init`): genera su propio
`root.sqfs` y una ISO de 8 MiB correcta.

### 6.4 Pruebas negativas

| Caso | Resultado |
|---|---|
| `--medium` con `CONFIG_ISO9660_FS=m` sin override | aborta (rc=1) con mensaje explícito |
| root que no es SquashFS | aborta: `not a SquashFS image (magic=6e6f7473)` |
| kernel sin firma `55AA` | aborta: `not a bootable x86 image` |
| `xorriso` ausente del PATH | aborta con rc=3 y lista de herramientas |

### 6.5 Incidencias encontradas y corregidas durante la validación

1. `grub-efi` de Alpine no incluye `squashfs.mod`; se retiró del conjunto de
   módulos (GRUB solo necesita `iso9660` para cargar kernel/initrd).
2. `mkfs.fat -F16` falla con imágenes EFI de 4–5 MiB; se usa FAT12 por debajo
   de 16 MiB.
3. `check_kernel_config` se ejecutaba dos veces en modo `--medium`; se
   reordenó el flujo.
4. Las mtimes de los symlinks del initramfs no se fijaban (`touch` sin `-h`),
   lo que hacía variar el SHA-256; ahora se normalizan con `-h` y fallback.
5. `xorriso` grababa fechas de los registros de directorio desde las mtimes del
   staging; se normaliza el árbol antes de empaquetar y se exporta
   `SOURCE_DATE_EPOCH`.
6. `mkfs.fat` usaba volume-id aleatorio; se fija con `-i 54504c4e --invariant`.
7. En modo embebido la cmdline solo listaba el root aunque las extensiones extra
   sí se copiaban a `/ext`; ahora se listan todas (las extra también se montan).
8. Exportar `SOURCE_DATE_EPOCH` hacía que `mksquashfs` abortara al combinarlo
   con `-mkfs-time/-all-time`; `ta_mksquashfs` ahora lo desactiva en la
   invocación y pasa solo las opciones explícitas.
9. `set -o pipefail` + `grep -q` provocaba falsos negativos por `SIGPIPE`
   cuando el productor era grande (`readelf`/`strings`). En OpenCode esto
   ocultó que el binario es musl dinámico; ahora el intérprete ELF es la
   comprobación autoritativa. Además, buscar la cadena `GNU C Library` daba un
   falso positivo en el binario musl; solo se aplica a binarios sin intérprete
   (estáticos).
10. `--root-dir` se empaquetaba antes de crear `$WORK`, por lo que
    `mksquashfs` no podía escribir `root.sqfs`; se crea el árbol de trabajo
    antes de `prepare_root` (probado con un rootdir sintético).

---

## 7. Tamaños medidos / estimados

| Artefacto | Tamaño | Estado |
|---|---|---|
| `tinyalpine-docker-28.3.3-r5.sqfs` | 71,843,840 B (68.5 MiB) | **medido** |
| `tinyalpine-rust-...sqfs` | ~200–250 MB | estimado; tope 500 MB |
| `tinyalpine-opencode-2.5.1.sqfs` | 124,370,944 B (118.6 MiB) | **medido** |
| ISO sintética (kernel 1 MiB) | 8.0 / 9.0 MiB | **medido** |
| `initramfs.cpio.zst` sintético | 1.25 MB / 0.82 MB | **medido** |

El tamaño real de Rust se escribirá en su manifiesto al construirlo.

---

## 8. Pasos reproducibles

```sh
# 1) Extensión Docker (host con Docker)
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /var/tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl squashfs-tools gcc musl-dev file &&
    TINYALPINE_EXT_OUT=/out extensions/docker/build-docker.sh'

# 2) Rust / OpenCode (mismo patrón, con xz o binutils/file)
TINYALPINE_EXT_OUT=/out extensions/rust-toolchain/build-rust-toolchain.sh
TINYALPINE_EXT_OUT=/out extensions/opencode/build-opencode.sh

# 3) Kernel e init (Sprints 1)
kernel/build.sh -j2
( cd core-rs && cargo build --release --target x86_64-unknown-linux-musl )

# 4) Root SquashFS + ISO
iso-builder/build-iso.sh \
  --kernel /var/tmp/tinyalpine-kernel/out/stage/boot/bzImage \
  --init core-rs/target/x86_64-unknown-linux-musl/release/init \
  --busybox /sbin/busybox --root /ruta/base.sqfs \
  --extension /ruta/tinyalpine-docker-28.3.3-r5.sqfs \
  --kernel-config /var/tmp/tinyalpine-kernel/out/config-6.18.67-x86_64 \
  --out /var/tmp/tinyalpine-iso

# 5) USB
sudo kernel/make-usb.sh --iso /var/tmp/tinyalpine-iso/tinyalpine-tinyalpine.iso \
  --device /dev/sdX --dry-run
```

Inspección estática sin descargar nada:

```sh
extensions/*/build-*.sh --check
iso-builder/build-iso.sh --check
```

---

## 9. Riesgos y límites reales

- **Sin arranque en firmware/QEMU.** `qemu-system-x86_64` no está disponible y
  no se instaló nada en el host. La ISO se validó estructuralmente (El Torito,
  MBR, ISO9660, imágenes), no con un arranque real. Es el principal pendiente
  para CI con QEMU/OVMF.
- **Rust sin build completo.** El host tiene ~386 MB en `/tmp`; los tarballs +
  staging + imagen superan ese espacio. Se validaron manifiestos, URLs y lógica;
  el build completo queda para un host con ~3 GB libres.
- **OpenCode depende del loader musl del base.** El binario upstream es dinámico
  (`/lib/ld-musl-x86_64.so.1`); el userland Alpine/musl lo aporta. En un base sin
  ese loader el binario no arranca.
- **Modo `--medium` bloqueado hoy.** REPORT-003 compila `CONFIG_ISO9660_FS=m`.
  El modo embebido funciona; para medio hay que reconstruir el kernel con `=y`
  o incluir el módulo en el initramfs.
- **Secure Boot no firmado.** El firmware UEFI debe aceptar `BOOTX64.EFI` sin
  firma o confiar en él manualmente.
- **Docker:** ventana de activación de <2 s, sin supervisión tras el relay, sin
  reinicio automático, sin rootless, sin red bridge/nftables por defecto. El
  socket es root-equivalente.
- **Extensiones read-only.** Cualquier escritura (`cargo` registry,
  `/var/lib/docker`, configuración de OpenCode) va al `upper` volátil salvo
  `tinyalpine.persist=`.
- **Extracción de `.apk` sin scripts.** No se ejecutan post-install; por diseño
  se evita systemd/OpenRC, pero algunas utilidades podrían requerir pasos
  adicionales que la receta no reproduce.
- **Tamaño de Rust.** La estimación (~220 MB) puede quedarse corta; el tope
  duro de 500 MB abortará el build antes que producir una imagen fuera de
  presupuesto.

---

## 10. Referencias

- `docs/reports/REPORT-003-kernel-build.md` — kernel 6.18.67, invariantes.
- `docs/reports/REPORT-004-core-init.md` — init, initramfs, overlay/pivot.
- `docs/reports/REPORT-005-tiny-apk.md` — conversión Alpine → SquashFS.
- `extensions/README.md`, `extensions/*/README.md`, `iso-builder/README.md`.
- `kernel/make-usb.sh` — grabación segura del medio híbrido.
