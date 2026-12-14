<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-013 — ISO híbrida en QEMU a 512 MB (BIOS + UEFI), TUI/CLI y glibc aislada

- **Rama:** `feat/sprint5-iso-and-tui-e2e`
- **Dominios:** A (core-rs), C (desktop/extensión) y E (ISO/arranque)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `a1f52c8` (merge de Sprint 4)
- **Estado:** arranque real desde `-cdrom` verificado en **BIOS (SeaBIOS)** y en
  **UEFI (OVMF + GRUB)** a `-m 512M`, con las utilidades TUI/CLI y la extensión
  glibc aislada ejercitadas **dentro de la VM**. El escritorio MangoWC del root
  reconstruido no arrancó por una limitación de ensamblado declarada en §10.

---

## 1. Resumen ejecutivo

Sprint 4 solo pudo arrancar la ISO con kernel/initrd directos e ISO como
virtio-blk, porque `ata/libata/ahci/ata_piix` son `=m` y el initramfs "media"
no llevaba módulos. En Sprint 5:

- El **initramfs transporta los módulos ATA/AHCI** (`--module`), se cargan con
  `insmod` por pasadas y el medio de arranque queda montado en `/media` (no se
  registra el nombre exacto del dispositivo). La **misma ISO**
  arranca por `-cdrom` en BIOS y en UEFI/OVMF.
- Dentro de la VM se ejecutan de verdad `tiny-sys`, `tiny-persist`
  (guardado+restauración), `tiny-apk` (`ondemand`, `ephemeral` y un caso de
  **dos procesos compartiendo montaje** con refcount `flock`) y la extensión
  **glibc aislada**, comprobando que la base sigue siendo musl.
- Se cierran los NITs de Sprint 3/4: refcount de `ephemeral` seguro entre
  procesos, guarda de `rm -rf`, `timeout` de QEMU con códigos de salida,
  detección de stage2 robusta y limpieza de avisos de consola.

Memoria real a 512 MB (sin OOM): BIOS **25 MB** usados en reposo y **27 MB**
tras las pruebas; UEFI **20/21 MB**; ZRAM zstd de ~119 MB sin usar.

---

## 2. NITs cerrados

| NIT | Origen | Cambio |
|---|---|---|
| Refcount `ephemeral` por proceso | Sprint 3 | `apk::modes::FileRefStore` + `SharedSession`: contador en `/run/tiny-apk/ref-<fnv64>.count`, mutado bajo `flock(LOCK_EX)`; montaje solo en `0→1` y desmontaje solo en `1→0`; recuperación de contadores/montajes obsoletos y rollback ante fallo de montaje. |
| `rm -rf "$GR"` sin guarda | Sprint 4 (NIT-1) | `scripts/sprint4-boot/lib-guard.sh` (`ta_guard_rm_root`) rechaza vacío, rutas relativas, `/`, directorios de sistema, `.`/`..`, `//`, barra final y symlinks; `assemble-guest-root.sh` aborta si falla. |
| QEMU sin `timeout` | Sprint 4 (NIT-2) | `run-text`, `run-desktop`, `run-iso-bios`, `run-iso-uefi` usan `timeout --kill-after` con `TA_QEMU_TIMEOUT`/`BOOT_TIMEOUT` y devuelven 0/1/2/3/124 (sin `|| true`). |
| Stage2 solo por marcador en `/run` | Sprint 4 (NIT-3) | `detect_stage2()` exige `/` montado como overlay/SquashFS (`root_is_composed`) **y** (`tinyalpine.stage=2` en cmdline **o** marcador en `/run` **o** `/etc/tinyalpine/.booted`), con tests unitarios. |
| Avisos no fatales en consola | Sprint 4 (NIT-4) | El grupo `render` se crea si falta; `rc.init` busca `udevd`/`udevadm` en varias rutas y avisa sin romper; `MESA_DEBUG=silent LIBGL_DEBUG=quiet` silencia el ruido cosmético de EGL manteniendo visibles los errores. |
| Arranque `-cdrom`/ATAs | Sprint 4 §7.1 | `build-initramfs.sh --module` descomprime `.ko.zst` a `/lib/modules/tinyalpine`; `init-media.sh` los carga por dependencias; `build-iso.sh --module` los reenvía y los registra en el manifiesto. |

---

## 3. Artefactos y hashes

| Artefacto | Bytes | SHA-256 |
|---|---:|---|
| `tinyalpine-tinyalpine.iso` | 121 634 816 | `7d2b3fddfa138a74514643971ecff3d1a1de29ab7487acaafa84327fe4b3b89a` |
| `root.sqfs` (zstd) | 103 743 488 | `971d2a444dc184d0fe16e4ae54900ce902c2fc82cf3029eff61246538d9d37c8` |
| `initramfs.cpio.zst` (media) | 1 204 310 | `f46dc9a1da3274ce44278be4ed85c7ccc9e6aad23b6479814c0f69565a722e6e` |
| `init` (Rust musl) | 469 232 | `e34323b0d4d38913b4dc770aa712af3f57d570704cda646c7d8f4f4f67ac39ba` |
| `bzImage` (6.18.67-tinyalpine) | 8 238 080 | `4fbaf3bc58a65777a32e411c00c13566b6e2ceb71dc05fd4f5636d4b04887b8e` |
| `busybox.static` | 1 034 152 | `f4da89750171ad460aba91b10594106f729ac0ea168de6f63ef9a2f47948a063` |
| `tinyalpine-glibc-2.36.sqfs` | 2 596 864 | `a7c09abf4e04dc2eb2f19ded21818857ae6308f4e31a3a856e715b5e1c40b2d3` |
| `libata.ko.zst` | 134 778 | `1be4d9fe60047521041345e738a1399d5917fc92024d9993e4f41f0a1503ceb5` |
| `libahci.ko.zst` | 22 323 | `a2d12328a16d8621bba5fe3f7123e96b4e5c5c6102f02fbd2954d22e5b1006af` |
| `ahci.ko.zst` | 15 453 | `ab0af8d285c437bb8bb9a6eef702ddb829fbe2ef7156388f7ae153cd7d74994a` |
| `ata_piix.ko.zst` | 9 856 | `46dedb0279709e8f0c2fdc3b3c9f0f2edd5e0cd9cb97f35807e8984f90201fc0` |

Manifiesto de la ISO (`iso/tinyalpine-tinyalpine.manifest.txt`):

```
mode         medium
cmdline      console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 \
             tinyalpine.ext=/ext/root.sqfs tinyalpine.ext=/ext/tinyalpine-glibc-2.36.sqfs
root         root.sqfs 971d2a44… 103743488
extension    tinyalpine-glibc-2.36.sqfs a7c09abf… 2596864
module       libata.ko.zst … · libahci.ko.zst … · ahci.ko.zst … · ata_piix.ko.zst …
xorriso      xorriso 1.5.6 · mksquashfs 4.6.1 · grub-mkstandalone 2.12
```

---

## 4. Ensamblado de la ISO híbrida

Los binarios musl se compilaron con la toolchain local (`jobs=1`) y el root se
empaquetó con `mksquashfs -comp zstd`. Los módulos ATA se extrajeron del
tarball del kernel (`lib/modules/6.18.67-tinyalpine/kernel/drivers/ata/`).

Reconstrucción (comando equivalente al usado para generar los artefactos):

```sh
iso-builder/build-iso.sh \
  --kernel   /home/usb/tmp/sprint5/boot/bzImage \
  --init     /home/usb/tmp/sprint5/init \
  --busybox  /home/usb/tmp/sprint5/busybox.static \
  --root     /home/usb/tmp/sprint5/out/root.sqfs \
  --extension /home/usb/tmp/sprint5/ext-out/tinyalpine-glibc-2.36.sqfs \
  --module   /home/usb/tmp/sprint5/modules/lib/modules/6.18.67-tinyalpine/kernel/drivers/ata/libata.ko.zst \
  --module   /home/usb/tmp/sprint5/modules/lib/modules/6.18.67-tinyalpine/kernel/drivers/ata/libahci.ko.zst \
  --module   /home/usb/tmp/sprint5/modules/lib/modules/6.18.67-tinyalpine/kernel/drivers/ata/ahci.ko.zst \
  --module   /home/usb/tmp/sprint5/modules/lib/modules/6.18.67-tinyalpine/kernel/drivers/ata/ata_piix.ko.zst \
  --medium \
  --out      /home/usb/tmp/sprint5/iso \
  --scratch  /home/usb/tmp/sprint5/iso-scratch
```

La extensión glibc se generó con el nuevo flag `--probe`, que adjunta un
binario enlazado contra glibc bajo `/opt/glibc/bin/tiny-glibc-probe` (fixture de
prueba, nunca en la base):

```sh
extensions/glibc-loader/build-glibc-loader.sh \
  --out /home/usb/tmp/sprint5/ext-out \
  --scratch /home/usb/tmp/sprint5/ext-scratch \
  --probe /home/usb/tmp/sprint5/tiny-glibc-probe
```

`build-initramfs.sh` verifica que cada módulo existe en el archivo final y
`build-iso.sh` lo anota en el manifiesto.

---

## 5. Arranque real BIOS desde `-cdrom`

Arnés: `scripts/sprint4-boot/run-iso-bios-512mb.sh` (`-machine q35 -cpu host
-enable-kvm -smp 2 -m 512 -cdrom ISO -boot d`, serial a fichero, monitor unix,
`timeout`). Evidencia: `/home/usb/tmp/sprint5/evidence-final/bios-serial.log`.

```text
tinyalpine: boot medium mounted at /media, /ext ready
<6>tinyalpine-init: starting TinyAlpine early init
<6>tinyalpine-init: zram zram1 comp_algorithm: [zstd]
<6>tinyalpine-init: zram swap enabled on /dev/zram1 (124993536 bytes)
<6>tinyalpine-init: 2 extension(s) configured
<6>tinyalpine-init: mounted /ext/root.sqfs … via /dev/loop0
<6>tinyalpine-init: mounted /ext/tinyalpine-glibc-2.36.sqfs … via /dev/loop1
<6>tinyalpine-init: switch root complete
<6>tinyalpine-init: exec real init /sbin/init
<6>tinyalpine-init: TinyAlpine init stage2: root already composed, handing over
<6>tinyalpine-init: exec stage2 init /etc/tinyalpine/rc.init
===== TinyAlpine stage2 init (BusyBox ash, PID 1) =====
cmdline: BOOT_IMAGE=/boot/bzImage console=tty0 console=ttyS0,115200 loglevel=4 …
…
--- free -m (idle) ---
Mem:  477  25  443  2  8  441
Swap: 119   0  119
…
===== text console boot verified =====
BOOT_TEXT_OK
[   12.270510] reboot: Power down
```

Verificación del arnés (rc de QEMU 0):

```text
ok: TinyAlpine
ok: boot medium mounted at /media
ok: zram swap enabled
ok: TinyAlpine stage2 init
ok: BOOT_TEXT_OK
ok: no Kernel panic
ok: no BUG:
BOOT_BIOS_CDROM_OK
```

El arranque lo hace **GRUB/El Torito desde el CD-ROM emulado** (medio de
arranque montado en `/media`; no se registra el nombre exacto del
dispositivo), no un kernel/initrd cargados por la línea de comandos de QEMU.

---

## 6. Arranque real UEFI (OVMF) desde `-cdrom`

Arnés: `scripts/sprint4-boot/run-iso-uefi-512mb.sh` (OVMF_CODE_4M read-only +
copia escribible de VARS, `-m 512`, `-cdrom`). Evidencia:
`/home/usb/tmp/sprint5/evidence-final/uefi-serial.log`. El firmware descubre el
CD-ROM y arranca la entrada GRUB `TinyAlpine`:

```text
BdsDxe: starting Boot0001 "UEFI QEMU DVD-ROM QM00005" …
GNU GRUB  version 2.12
*TinyAlpine
tinyalpine: boot medium mounted at /media, /ext ready
<6>tinyalpine-init: zram swap enabled on /dev/zram1 (123461632 bytes)
<6>tinyalpine-init: switch root complete
===== TinyAlpine stage2 init (BusyBox ash, PID 1) =====
--- zramctl ---
/dev/zram1 zstd  117.7M  4K  58B  20K  [SWAP]
--- free -m (idle) ---
Mem:  471  20  443  2  8  440
Swap: 118   0  118
…
BOOT_TEXT_OK
[   11.871218] reboot: Power down
```

```text
qemu rc=0, serial log: …/uefi-serial.log
ok: TinyAlpine
ok: boot medium mounted at /media
ok: zram swap enabled
ok: TinyAlpine stage2 init
ok: BOOT_TEXT_OK
ok: no Kernel panic
ok: no BUG:
BOOT_UEFI_CDROM_OK
```

---

## 7. TUI/CLI y extensión glibc dentro de la VM

Ejecutado por `rc.init` en ambos arranques. Marcadores de
`evidence-final/bios-serial.log` (UEFI idéntico, líneas entre paréntesis):

### 7.1 `tiny-sys`

```text
--- tiny-sys zram ---
zram0: no configurado
--- tiny-sys zram --dry-run ---
$ cat /sys/block/zram0/disksize /sys/block/zram0/mem_used_total /sys/block/zram0/mm_stat
--- tiny-sys service (dry-run) ---
$ rc-service seatd status
```

### 7.2 `tiny-persist` — guardado y restauración

```text
backup ok: 121 files, 65 dirs, 32 symlinks, 6049084 bytes, 121 verified
  -> /run/tinyalpine/persist-test/tinyalpine-backup/gen-1797202400-000099
restore ok: 65 dirs, 121 files, 32 symlinks, 6049084 bytes, 121 verified
TINY_PERSIST_ROUNDTRIP_OK
```

Solo se usan rutas bajo `/run` y `/home`; no se toca ningún disco real.

### 7.3 `tiny-apk` — `ondemand`, `ephemeral` y montaje compartido

```text
TinyAlpine ephemeral SquashFS loop-mount OK
demo: exit=0 refs=1 desmontado=false
TINY_APK_ONDEMAND_MOUNTED_OK
TINY_APK_ONDEMAND_UMOUNT_OK

demo: exit=0 refs=0 desmontado=true
TINY_APK_EPHEMERAL_UNMOUNTED_OK

TINY_APK_HOLDER_START
TINY_APK_SHARED_MOUNTED_BEFORE_SECOND_OK
second: exit=0 refs=1 desmontado=false
TINY_APK_SECOND_DID_NOT_UNMOUNT_OK
TINY_APK_HOLDER_EXIT
holder: exit=0 refs=0 desmontado=true
TINY_APK_UNMOUNT_AFTER_LAST_USER_OK
```

El caso compartido son **dos procesos `tiny-apk` reales**: el segundo no
desmonta mientras el primero mantiene la referencia, y el último en salir deja
el montaje limpio. Es la prueba de integración del `flock` de §2.

### 7.4 Extensión glibc aislada — la base sigue musl

```text
base loader: -rwxr-xr-x 1 root root 662120 … /lib/ld-musl-x86_64.so.1
GLIBC_IN_BASE_ABSENT_OK
ldd /sbin/init:
	/lib/ld-musl-x86_64.so.1 (0x7fdb0e5d4000)
BASE_INIT_MUSL_OK
-rwxr-xr-x 1 root root 215000 … /opt/glibc/lib/ld-linux-x86-64.so.2
GLIBC_2.2.5
GLIBC-ISOLATED-PROBE-OK pid=139
GLIBC_ISOLATED_PROBE_OK
```

El binario glibc se ejecuta con el loader de `/opt/glibc`; no hay
`libc.so.6` en `/lib`/`/usr/lib` y el `init` sigue enlazado a musl.

---

## 8. Memoria

| Escenario | `Mem total` | `used` | `free` | `available` | `Swap` | ZRAM |
|---|---:|---:|---:|---:|---:|---|
| BIOS en reposo | 477 | 25 | 443 | 441 | 119/0 | zstd 119.2M, 4K datos |
| BIOS tras las pruebas | 477 | 27 | 409 | 426 | 119/0 | zstd 119.2M |
| UEFI en reposo | 471 | 20 | 443 | 440 | 118/0 | zstd 117.7M, 4K datos |
| UEFI tras las pruebas | 471 | 21 | 409 | 426 | 118/0 | zstd 117.7M |

Sin OOM y con swap ZRAM prácticamente sin usar; el buffer/cache (41 MB) es
recuperable. La diferencia de total (477 vs 471) es la memoria que reserva el
firmware UEFI/OVMF.

---

## 9. Pruebas automáticas

- `cargo test` (musl, `x86_64-unknown-linux-musl`): **106 tests OK**, 0 fallos
  (`init` 10, `tiny-apk` 71, `tiny-net` 6, `tiny-persist` 14, `tiny-sys` 5).
  Incluye los tests nuevos de stage2 (`stage2_requires_a_composed_root`,
  `cmdline_parses_stage_flag`) y de refcount (`file_ref_store_counts_under_lock`,
  `file_ref_store_lock_is_exclusive_between_descriptors`,
  `shared_session_keeps_mount_while_other_process_holds_ref`,
  `shared_session_recovers_stale_mount_and_stale_counter`,
  `shared_session_rolls_back_ref_on_mount_failure`).
- `scripts/sprint4-boot/test-assemble-guard.sh`: **17 casos** (rechaza `/`,
  `/etc`, `/usr`, relativas, `..`, `//`, barra final, symlink; acepta rutas
  profundas temporales) → `guard tests: all passed`.
- `bash -n` sobre todos los scripts del sprint: OK.

---

## 10. Limitaciones honestas

1. **Escritorio en el root de Sprint 5:** el `guest-root` de este sprint se
   ensambló con la lista de paquetes antigua (solo `eudev-libs`, sin el binario
   `/sbin/udevd`), así que `libinput` no enumeró dispositivos y MangoWC salió
   con `DESKTOP_FAIL: no Wayland socket`
   (`evidence-final/desktop-serial.log`). El script `assemble-guest-root.sh` de
   esta rama ya incluye `eudev` + `libinput-udev` y el escritorio quedó
   verificado en Sprint 4 (REPORT-012); falta reconstruir el root y revalidar.
   No afecta al alcance de Sprint 5 (BIOS/UEFI + TUI/CLI + glibc), que sí está
   verificado.
2. Solo se prueba con QEMU/KVM (SeaBIOS y OVMF), no con firmware/hardware real.
3. GPU: `kms_swrast`; sin aceleración virgl/hardware (ya declarado en Sprint 4).
4. `tiny-net` no tiene interfaz en estas pruebas (`-net none`) y `iw` no está
   instalado; su salida es informativa, no forma parte del alcance.
5. Sin prueba de estrés a 512 MB con muchas aplicaciones (el consumo en reposo y
   tras las herramientas es bajo, pero no se satura la memoria a propósito).
6. Aviso cosmético residual: Mesa sigue registrando `eglQueryDeviceStringEXT`
   en algunos arranques pese a `MESA_DEBUG=silent`; no es fatal.

---

## 11. Reproducibilidad

```sh
# 1) Binarios musl (host lento: jobs=1)
cargo build --release --target x86_64-unknown-linux-musl \
  --manifest-path core-rs/Cargo.toml --bins
cargo build --release --target x86_64-unknown-linux-musl \
  --manifest-path desktop/Cargo.toml --bins

# 2) Root del guest (Alpine 3.22 + binarios + overlay + rc.init)
scripts/sprint4-boot/assemble-guest-root.sh     # dentro de Alpine 3.22
mksquashfs "$GR" out/root.sqfs -noappend -comp zstd \
  -Xcompression-level 19 -b 131072 -all-root -no-xattrs -no-progress -processors 1

# 3) Extensión glibc aislada (con probe)
extensions/glibc-loader/build-glibc-loader.sh --out ext-out --scratch ext-scratch \
  --probe tiny-glibc-probe

# 4) ISO híbrida con módulos ATA en el initramfs
iso-builder/build-iso.sh --kernel boot/bzImage --init init --busybox busybox.static \
  --root out/root.sqfs --extension ext-out/tinyalpine-glibc-2.36.sqfs \
  --module modules/.../libata.ko.zst --module modules/.../libahci.ko.zst \
  --module modules/.../ahci.ko.zst --module modules/.../ata_piix.ko.zst \
  --medium --out iso --scratch iso-scratch

# 5) Arranque y verificación a 512 MB
TA_QEMU_TIMEOUT=180 scripts/sprint4-boot/run-iso-bios-512mb.sh  evidence/
TA_QEMU_TIMEOUT=180 scripts/sprint4-boot/run-iso-uefi-512mb.sh  evidence/
```

Los logs completos de esta entrega están en
`/home/usb/tmp/sprint5/evidence-final/` (no versionados).
