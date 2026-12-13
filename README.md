<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<p align="center">
  <img src="assets/logo.svg" alt="TinyAlpine" width="360">
</p>

# TinyAlpine

**TinyAlpine** fusiona la arquitectura volátil en RAM y la persistencia
explícita de Tiny Core Linux con el ecosistema binario de Alpine Linux
(`musl` + `apk`), reescribiendo las herramientas base y el entorno mínimo en
**Rust** estático, bajo licencia **GPL-3.0-or-later**.

El sistema arranca desde un initramfs mínimo, activa **ZRAM con zstd** en los
primeros milisegundos y compone la raíz con capas **SquashFS de solo lectura**
sobre **overlayfs**. Nada se descomprime en `/`: las extensiones se montan, no
se copian, y el `upper` volátil vive en ZRAM.

## Filosofía

- **Volátil por defecto, persistente por decisión.** Un apagón no deja basura;
  la persistencia se declara explícitamente (`tinyalpine.persist=`).
- **Cero bloatware.** Sin `glibc`, `systemd`, GTK, Qt ni Electron en la base.
- **Todo cabe en 2 GB de RAM.** Kernel, init, userland y daemons base deben
  vivir holgadamente en ese presupuesto.
- **Reproducible o no existe.** Versiones y SHA-256 fijados; las recetas fallan
  si un artefacto no coincide.
- **Extensiones inmutables.** Rust, Docker y OpenCode llegan como imágenes
  SquashFS montadas en solo lectura.

## Requisitos

| Recurso | Mínimo |
|---|---|
| CPU | x86_64 (BIOS o UEFI) |
| RAM | **2 GB** (base en reposo ≤ 130 MB objetivo) |
| Arranque | USB/ISO híbrida; Secure Boot desactivado o clave propia |
| Build | Linux con ~3 GB libres, `bash`, `make`, `gcc`, `flex`, `bison`, `xorriso`, `squashfs-tools` |

## Estado del proyecto

Sprint 2 (extensiones + ISO) construido sobre la integración del Sprint 1:

| Dominio | Ruta | Estado |
|---|---|---|
| Kernel mínimo reproducible (Linux 6.18.67) | `kernel/` | scripts completos, compilación pendiente de toolchain |
| init PID 1 + `tiny-persist` (Rust/musl) | `core-rs/` | código y tests; compilación pendiente de toolchain |
| `tiny-apk` (Alpine → SquashFS) | `core-rs/tiny-apk/` | módulos y CLI; idem |
| Extensiones Rust / Docker / OpenCode | `extensions/` | recetas, pins y supervisor listos |
| ISO híbrida BIOS/UEFI | `iso-builder/` | ensamblador completo, validado en contenedor |

**Límites conocidos:** el host de desarrollo no tiene `rustc`, `flex`/`bison`
ni QEMU, por lo que no se ha compilado el kernel, ni el init, ni se ha
arrancado la ISO en firmware real. Cada reporte documenta qué se validó de
verdad y qué queda para un host de build/CI. Ver
[`docs/reports/REPORT-008-extensions-iso.md`](docs/reports/REPORT-008-extensions-iso.md).

## Arquitectura en una imagen

```
firmware (BIOS/UEFI)
   └─ isolinux | GRUB EFI
        └─ bzImage (zstd) + initramfs.cpio.zst
             └─ init (Rust musl, PID 1)
                  ├─ devtmpfs / proc / sys / tmpfs
                  ├─ ZRAM zstd + swap (early)
                  ├─ loop + squashfs (lower, solo lectura)
                  ├─ overlayfs (upper: ZRAM o partición persistente)
                  └─ pivot_root → /sbin/init real
```

## Guía de build

### 1. Kernel

```sh
kernel/build.sh --check          # informe estático, no instala nada
kernel/build.sh -j2              # bzImage + módulos + métricas
```

Detalle y versiones en [`docs/reports/REPORT-003-kernel-build.md`](docs/reports/REPORT-003-kernel-build.md).

### 2. Init (Rust + musl)

```sh
cd core-rs
cargo build --release --target x86_64-unknown-linux-musl
```

Detalle en [`docs/reports/REPORT-004-core-init.md`](docs/reports/REPORT-004-core-init.md).

### 3. Extensiones SquashFS

```sh
docker run --rm -v "$PWD:/src:ro" -w /src -v /tmp/tinyalpine-out:/out \
  alpine:3.22 sh -c '
    apk add --no-cache bash curl squashfs-tools gcc musl-dev file &&
    TINYALPINE_EXT_OUT=/out extensions/docker/build-docker.sh'
```

Recetas y tamaños: [`extensions/README.md`](extensions/README.md).

### 4. ISO híbrida

```sh
iso-builder/build-iso.sh \
  --kernel /ruta/bzImage --init /ruta/init --busybox /sbin/busybox \
  --root /ruta/base.sqfs --extension /ruta/docker.sqfs \
  --out /tmp/tinyalpine-iso
```

Detalle en [`iso-builder/README.md`](iso-builder/README.md). El resultado es
una ISO BIOS+UEFI con MBR híbrido y dos entradas El Torito.

## Crear un USB de arranque

```sh
sudo kernel/make-usb.sh --iso out/tinyalpine.iso --device /dev/sdX --dry-run
sudo kernel/make-usb.sh --iso out/tinyalpine.iso --device /dev/sdX --verify
```

El grabador comprueba que el destino es un disco completo, no está montado, no
es el disco del sistema y cabe la imagen; exige confirmación tipada y puede
verificar el SHA-256 releído. Ver [`kernel/make-usb.sh`](kernel/make-usb.sh).

## Reportes

- [REPORT-001](docs/reports/REPORT-001-tinycore-audit.md) — auditoría Tiny Core
- [REPORT-002](docs/reports/REPORT-002-alpine-apk-bridge.md) — Alpine/apk
- [REPORT-003](docs/reports/REPORT-003-kernel-build.md) — kernel
- [REPORT-004](docs/reports/REPORT-004-core-init.md) — init Rust
- [REPORT-005](docs/reports/REPORT-005-tiny-apk.md) — `tiny-apk`
- [REPORT-008](docs/reports/REPORT-008-extensions-iso.md) — extensiones + ISO

## Licencia

TinyAlpine se distribuye bajo **GNU General Public License v2.0**
(`GPL-3.0-or-later`). Todo archivo propio lleva la cabecera
`SPDX-License-Identifier: GPL-3.0-or-later`. El texto de la licencia está en
<https://www.gnu.org/licenses/old-licenses/gpl-2.0.html>. Las dependencias de
terceros conservan sus licencias originales y se agregan como componentes
separados, no enlazados con el código GPL-3.0-or-later-only: Rust (MIT/Apache-2.0),
Docker (Apache-2.0), Alpine (varias licencias libres) y OpenCode (MIT). El
toolchain empaquetado incluye `gcc`/`g++` **GPLv3+ con excepción de runtime**;
son herramientas ejecutables independientes, por lo que su agregación no
relicencia TinyAlpine. El release de OpenCode no trae archivo `LICENSE`: la
receta lo advierte y no relicencia el binario. Revisa los términos upstream
antes de redistribuir esas extensiones.
