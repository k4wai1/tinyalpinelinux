<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-014 — ISO híbrida unificada con escritorio Wayland real (MangoWC + foot)

- **Rama:** `feat/sprint6-unified-iso`
- **Base:** `f8ceaad` (merge de Sprint 5)
- **Dominios:** B (core-rs), C (desktop), E (ISO/arranque) y `scripts/`
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-14
- **Estado:** una **única ISO híbrida** arranca a `-m 512` en **BIOS (SeaBIOS)**
  y **UEFI (OVMF + GRUB)**, y la **misma ISO** (kernel + initramfs extraídos de
  ella, ISO adjunta como `virtio-blk` de solo lectura) levanta **MangoWC + foot**
  con `DESKTOP_READY` y captura de pantalla real. Se cierran los hallazgos
  MAYOR/MENOR del revisor de Sprint 5.

---

## 1. Resumen ejecutivo

Sprint 5 dejó dos problemas abiertos: (1) hallazgos de revisión sobre el
`init` (fast-path de stage 2 sin comprobar el root compuesto), las guardas de
rutas de borrado y el silenciamiento de errores de `release`, y (2) el
escritorio no arrancaba porque el `root.sqfs` **no contenía `/sbin/udevd`**
(`eudev` no se instaló en el ensamblado), de modo que libinput no enumeraba
ningún dispositivo y MangoWC abortaba.

En Sprint 6 se corrigen ambos frentes y se reconstruye un **root + ISO
unificados**:

- El `apk add` del ensamblado ahora instala `eudev` (con `/sbin/udevd`),
  `pango`, `cairo` y `mesa{,-egl,-gbm}`; el script **falla cerrado** si
  `/sbin/udevd` no aparece.
- Se corrige un bug del ensamblado que creaba los applets de BusyBox como
  symlinks **absolutos al path del host**, por lo que dentro del guest
  desaparecían `grep`, `free`, `sync`, `poweroff`, `dirname`, etc. Ahora son
  symlinks **relativos** (`applet -> busybox`).
- Se arreglan los cuatro hallazgos de revisión con tests.
- La ISO resultante se verifica en BIOS, UEFI y sesión gráfica **sobre el mismo
  artefacto** (`sha256 7d2fab41…`).

---

## 2. Correcciones de los hallazgos de Sprint 5

### A) MAYOR-1 — fast-path de stage 2 exige root compuesto

`core-rs/src/bin/init.rs`: el fast-path (`/run/tinyalpine/booted` existe)
entraba directo en `stage2()` sin comprobar que `/` fuese el overlay/SquashFS.
Ahora usa la función pura `stage2_fast_path(runtime_marker, root_composed)`:

```rust
let runtime_marker = Path::new(BOOTED_MARKER).exists();
let root_composed = root_is_composed();
if stage2_fast_path(runtime_marker, root_composed) {
    return stage2();
}
if runtime_marker {
    warn("runtime marker present but / is not a composed root; ignoring it");
}
```

La decisión posterior `detect_stage2(...)` sigue exigiéndolo y ahora reutiliza
el mismo `root_composed`. Un marcador suelto en `/run` sin overlay **nunca**
da stage 2.

Test nuevo: `stage2_fast_path_needs_a_composed_root`
(`!(true,false)`, `!(false,*)`, `(true,true)`), más el existente
`stage2_requires_a_composed_root`.

### B) MAYOR-2 — guardas de borrado contra symlinks intermedios

`scripts/sprint4-boot/lib-guard.sh` (`ta_guard_rm_root`) ahora, además de las
comprobaciones previas (vacío, relativa, `/`, `//`, `.`/`..`, barra final,
too-shallow, directorios de sistema y symlink final):

1. Recorre **cada componente** del padre y rechaza cualquier **symlink
   intermedio** (un `parent -> /etc` ya no puede redirigir un `rm -rf`).
2. Canonicaliza el padre con `realpath -e` y rechaza si la ruta canónica
   **difiere** de la léxica o cae dentro de un árbol de sistema vetado.
3. Si el padre no existe, valida el ancestro existente más profundo (el
   recorrido anterior ya descarta symlinks); lo que se crea por debajo no puede
   ser redirigido.

Tests negativos nuevos en `test-assemble-guard.sh`:

```sh
ln -s /etc "$tmp/parent";   expect_reject "$tmp/parent/guest-root"
ln -s /usr "$tmp/usrlink";  expect_reject "$tmp/usrlink/guest-root"
mkdir -p "$tmp/nested/deep"; expect_accept "$tmp/nested/deep/guest-root"
```

Resultado: `guard tests: all passed` (22 casos).

**Auditoría `core-rs` / `tiny-persist`:** la validación y la restauración ya
usan `openat(O_NOFOLLOW|O_DIRECTORY)` componente a componente
(`open_parent_dir`) y `*at()` desde el fd del padre; no siguen symlinks
intermedios. Se añadió el test de regresión
`open_parent_dir_rejects_intermediate_symlink`. No se debilitó ninguna
comprobación existente.

### C) MENOR — error combinado de `run` + `release`

`core-rs/src/apk/modes.rs`: en `SharedSession::run` (y por coherencia en
`EphemeralSession::run`), si el comando falla **y** la liberación/desmontaje
también, ya no se silencia el error de release:

```rust
Err(release_error) => match run_result {
    Ok(_) => return Err(release_error),
    Err(run_error) => return Err(format!(
        "command failed: {run_error}; release/unmount failed: {release_error}"
    )),
},
```

Test nuevo `shared_session_reports_run_and_release_errors_together` (falla
`run` y falla `unmount`; el mensaje contiene ambos). Se conserva
`shared_session_rolls_back_ref_on_mount_failure`.

### D) MENOR — overclaim del dispositivo óptico + endurecer arneses

- `docs/reports/REPORT-013-hybrid-iso-and-tui-e2e.md`: se elimina la afirmación
  de `/dev/sr0` (los logs no lo registran) y se redacta como “medio de arranque
  montado en `/media`; no se registra el nombre exacto del dispositivo”.
- `run-iso-bios-512mb.sh` y `run-iso-uefi-512mb.sh` exigen ahora, además,
  `switch root complete` y `GLIBC_ISOLATED_PROBE_OK`.

Todos los tests de `core-rs` pasan (109/109; ejecutados con
`cargo test --no-fail-fast --target x86_64-unknown-linux-musl`, `jobs=1`) con
el siguiente desglose EXACTO por suite (binario):

```text
src/bin/init.rs:         11 passed
src/bin/tiny-apk.rs:     72 passed
src/bin/tiny-net.rs:      6 passed
src/bin/tiny-persist.rs: 15 passed
src/bin/tiny-sys.rs:      5 passed
```

(`72` corresponde a `src/bin/tiny-apk.rs`, no a una librería `apk`; los `6` son
`src/bin/tiny-net.rs`, no el binario `tiny-apk`.) Las suites de `desktop/`
(`tiny-launcher` 6, `tiny-panel` 2, `tiny-ui` 7) se ejecutan aparte y no se
suman a esos 109.

---

## 3. Fixes de ensamblado del root (causa real del fallo de escritorio)

### 3.1 `udevd` ausente

El `root.sqfs` de Sprint 5 **no** contenía `/sbin/udevd`: el paquete `eudev`
no estaba en el árbol instalado (solo `eudev-libs`), así que el `rc.init`
imprimía `udevd not found; libinput may see no devices` y MangoWC abortaba con
`libinput initialization failed, no input devices`.

`scripts/sprint4-boot/assemble-guest-root.sh` ahora:

- instala explícitamente `eudev`, `pango`, `cairo`, `mesa`, `mesa-egl`,
  `mesa-gbm`;
- comprueba `/sbin/udevd` y, si `eudev` lo dejara en otra ruta
  (`/usr/sbin`, `/lib/udev`, `/usr/lib/udev`, `/bin`), crea el symlink
  `/sbin/udevd -> …`; si no existe en ningún sitio, **aborta**;
- reporta `udevd` y `udevadm` en la salida del ensamblado.

Evidencia del ensamblado:

```text
[guest] udevd: -rwxr-xr-x 1 root root 256384 Nov 29 19:06 /sbin/udevd
[guest] udevadm: /bin/udevadm
[guest] done: 303M
```

### 3.2 Applets de BusyBox rotos (symlinks absolutos)

`busybox --install -s "$GR/bin"` creaba enlaces del tipo
`free -> /home/usb/tmp/sprint6/guest-root/bin/busybox`, inexistente dentro del
guest: `free/head/grep/sync/poweroff/dirname/…` desaparecían y `rc.init`
fallaba (incluido el `poweroff` final, que provocaba un *Kernel panic*
artificial tras `BOOT_TEXT_OK`). Ahora se generan enlaces **relativos**:

```sh
for applet in $("$GR/bin/busybox" --list); do
    [ "$applet" = busybox ] && continue
    ln -sfn busybox "$GR/bin/$applet"
done
```

Verificación: `free -> busybox`, `grep -> busybox`, `poweroff -> busybox`, etc.

---

## 4. Artefactos (tamaños y hashes)

| Artefacto | Bytes | SHA-256 |
|---|---:|---|
| ISO `tinyalpine-tinyalpine.iso` | 117 440 512 | `7d2fab41723dd287e8953b998b7579fc804c21503302a2ef504572cd1019e763` |
| `root.sqfs` | 99 303 424 | `d70a5a07f7766f3fd2dcda8ed01d3eb5c6c99c7ace73f31a8511d74e2b0268a3` |
| `init` (musl static-pie) | 469 232 | `f3b67f475ece7196baffe02845161d48ef7b7dd2c43f449e20333b0124548b25` |
| `bzImage` 6.18.67 | 8 238 080 | `4fbaf3bc58a65777a32e411c00c13566b6e2ceb71dc05fd4f5636d4b04887b8e` |
| `initramfs.cpio.zst` | 1 204 408 | `0314552f4542bbd24edf5d4db8a39092c52a76be4c8792b87bcec42375cd6afa` |
| `busybox.static` | 1 034 152 | `f4da89750171ad460aba91b10594106f729ac0ea168de6f63ef9a2f47948a063` |
| glibc ext `tinyalpine-glibc-2.36.sqfs` | 2 596 864 | `a7c09abf4e04dc2eb2f19ded21818857ae6308f4e31a3a856e715b5e1c40b2d3` |
| `libata.ko.zst` | 134 778 | `1be4d9fe60047521041345e738a1399d5917fc92024d9993e4f41f0a1503ceb5` |
| `libahci.ko.zst` | 22 323 | `a2d12328a16d8621bba5fe3f7123e96b4e5c5c6102f02fbd2954d22e5b1006af` |
| `ahci.ko.zst` | 15 453 | `ab0af8d285c437bb8bb9a6eef702ddb829fbe2ef7156388f7ae153cd7d74994a` |
| `ata_piix.ko.zst` | 9 856 | `46dedb0279709e8f0c2fdc3b3c9f0f2edd5e0cd9cb97f35807e8984f90201fc0` |

Binarios de escritorio incluidos: `tiny-panel` 706 768 B, `tiny-launcher`
764 112 B (musl static-pie), más `mango` (681 984 B) y `foot` (450 080 B).

El kernel y el initramfs **extraídos de la propia ISO** con `xorriso` coinciden
byte a byte con los hashes anteriores (`4fbaf3bc…`, `0314552f…`).

---

## 5. Comandos exactos de construcción

```sh
W=/home/usb/tmp/sprint6
export PATH=/home/usb/.cache/tinyalpine-rust/prefix-gnu/bin:$PATH
export CARGO_HOME=/home/usb/.cache/tinyalpine-rust/cargo
export CARGO_BUILD_JOBS=1

# Binarios musl estáticos
CARGO_TARGET_DIR=$W/target-core cargo build --release \
  --target x86_64-unknown-linux-musl --manifest-path core-rs/Cargo.toml --bins
CARGO_TARGET_DIR=$W/target-desktop cargo build --release \
  --target x86_64-unknown-linux-musl --manifest-path desktop/Cargo.toml --bins

# Guest root (Alpine 3.22, con apk + squashfs/syslinux/mtools/xorriso/grub)
docker run --rm -v /home/usb:/home/usb \
  -w /home/usb/tinyalpine-worktrees/feat-sprint6-unified-iso \
  -e TINYALPINE_SPRINT4=$W -e TINYALPINE_GUEST_ROOT=$W/guest-root \
  alpine:3.22 sh -c 'apk add --no-cache bash squashfs-tools syslinux mtools \
    dosfstools xorriso grub grub-efi zstd cpio binutils file coreutils >/dev/null \
    && bash scripts/sprint4-boot/assemble-guest-root.sh'

# root.sqfs (zstd, all-root, sin xattrs, 1 procesador)
mksquashfs $W/guest-root $W/out/root.sqfs \
  -comp zstd -all-root -no-xattrs -processors 1 -noappend

# ISO híbrida medium (kernel, init, busybox, root, glibc ext, 4 módulos ATA)
M=$W/modules/lib/modules/6.18.67-tinyalpine/kernel/drivers/ata
HOME=/home/usb bash iso-builder/build-iso.sh \
  --kernel $W/boot/bzImage \
  --init $W/target-core/x86_64-unknown-linux-musl/release/init \
  --busybox $W/boot/busybox.static \
  --root $W/out/root.sqfs \
  --extension $W/ext-out/tinyalpine-glibc-2.36.sqfs \
  --module $M/libata.ko.zst --module $M/libahci.ko.zst \
  --module $M/ahci.ko.zst --module $M/ata_piix.ko.zst \
  --medium --kernel-config /home/usb/tmp/sprint5/kernel/boot/config-6.18.67-x86_64 \
  --out $W/iso --scratch $W/iso-build --keep
```

Arneses de verificación (un único QEMU `-m 512` a la vez, siempre con
`timeout`):

```sh
TINYALPINE_SPRINT5=$W TA_QEMU_TIMEOUT=200 \
  bash scripts/sprint4-boot/run-iso-bios-512mb.sh  $W/evidence
TINYALPINE_SPRINT5=$W TA_QEMU_TIMEOUT=200 \
  bash scripts/sprint4-boot/run-iso-uefi-512mb.sh  $W/evidence

# Escritorio sobre la MISMA ISO: kernel/initramfs extraídos de ella y la ISO
# adjunta como virtio-blk de solo lectura (cmdline por defecto es texto).
xorriso -osirrox on -indev $W/iso/tinyalpine-tinyalpine.iso \
  -extract /boot/bzImage $W/iso-build/boot/bzImage \
  -extract /boot/initramfs.cpio.zst $W/iso-build/boot/initramfs.cpio.zst
TINYALPINE_SPRINT4=$W ISO=$W/iso/tinyalpine-tinyalpine.iso \
  KERNEL=$W/iso-build/boot/bzImage INITRD=$W/iso-build/boot/initramfs.cpio.zst \
  BOOT_TIMEOUT=260 bash scripts/sprint4-boot/run-desktop-512mb.sh $W/evidence
```

`run-desktop-512mb.sh` envía ahora, tras `DESKTOP_READY`, el binding de cambio
de layout de MangoWC (`SUPER+n`, por defecto `meta_l-n`, configurable con
`TA_DESKTOP_LAYOUT_KEY`) para que una única ventana foot ocupe la pantalla y la
captura muestre panel + contenido con claridad.

---

## 6. Verificación real en QEMU (`-m 512`, misma ISO)

### 6.1 BIOS (`-cdrom`, El Torito)

El arnés valida ahora, *antes* de arrancar, que la ISO contiene la imagen El
Torito BIOS (`xorriso -report_el_torito plain`: `BIOS y` y
`/isolinux/isolinux.bin`); el log serial del guest empieza en el init porque
SeaBIOS/GRUB no se capturan en este arnés, pero el camino BIOS queda probado por
esa comprobación más `-cdrom -boot d`.

Log `/home/usb/tmp/sprint6/evidence/bios-serial.log`:

```text
tinyalpine: boot medium mounted at /media, /ext ready
<6>tinyalpine-init: zram swap enabled on /dev/zram1 (124993536 bytes)
<6>tinyalpine-init: mounted /ext/root.sqfs on /run/tinyalpine/lower/00-root via /dev/loop0
<6>tinyalpine-init: mounted /ext/tinyalpine-glibc-2.36.sqfs … via /dev/loop1
<6>tinyalpine-init: switch root complete
<6>tinyalpine-init: exec stage2 init /etc/tinyalpine/rc.init
/dev/zram1 zstd        119.2M    4K   58B   20K         [SWAP]
--- free -m (idle) ---
Mem:            477          19         449           2           9         446
Swap:           119           0         119
GLIBC_ISOLATED_PROBE_OK
--- free -m (after tools) ---
Mem:            477          21         437           3          19         442
Swap:           119           0         119
BOOT_TEXT_OK
```

```text
ok: TinyAlpine
ok: boot medium mounted at /media
ok: zram swap enabled
ok: TinyAlpine stage2 init
ok: switch root complete
ok: BOOT_TEXT_OK
ok: GLIBC_ISOLATED_PROBE_OK
ok: no Kernel panic
ok: no BUG:
BOOT_BIOS_CDROM_OK
```

### 6.2 UEFI/OVMF (`-cdrom`, GRUB EFI)

Log `/home/usb/tmp/sprint6/evidence/uefi-serial.log`:

```text
tinyalpine: boot medium mounted at /media, /ext ready
<6>tinyalpine-init: zram swap enabled on /dev/zram1 (123457536 bytes)
<6>tinyalpine-init: switch root complete
<6>tinyalpine-init: exec stage2 init /etc/tinyalpine/rc.init
/dev/zram1 zstd        117.7M    4K   58B   20K         [SWAP]
--- free -m (idle) ---
Mem:            471          26         436           2           9         434
Swap:           118           0         118
GLIBC_ISOLATED_PROBE_OK
BOOT_TEXT_OK
```

```text
BOOT_UEFI_CDROM_OK
```

### 6.3 Escritorio real (misma ISO, `tinyalpine.desktop=1`)

Log `/home/usb/tmp/sprint6/evidence/tb-serial-a.log`:

```text
===== desktop: MangoWC + foot =====
--- DRM/KMS devices ---
crw-rw----  root video 226,0   card0
crw-rw-rw-  root render 226,128 renderD128
--- evdev input devices ---
crw-rw----  root input 13,64 event0
crw-rw----  root input 13,65 event1
crw-rw----  root input 13,66 event2
crw-rw----  root input 13,67 event3
crw-rw----  root input 13,68 event4
WAYLAND_DISPLAY=wayland-0
foot pid 323 alive
--- RSS (VmRSS kB) ---
mango[188]: VmRSS:  145564 kB
tiny-panel[321]: VmRSS:  628 kB
foot[323]: VmRSS:  12068 kB
--- free -m (desktop) ---
Mem:  477  79  42  42  355  344
Swap: 119   0 119
DESKTOP_READY
```

No aparece ya `udevd not found`; libinput enumera `event0..event4` y MangoWC
permanece vivo (`VmRSS`), con `foot` vivo.

**Capturas** (dos `screendump` → PNG, inspeccionadas):

| Fichero | Bytes | Dimensiones | Colores | Media |
|---|---:|---|---:|---:|
| `/home/usb/tmp/sprint6/evidence/tb-shot-01.png` | 9 217 | 1280×800 | 225 | 0.141661 |
| `/home/usb/tmp/sprint6/evidence/tb-shot-02.png` | 9 217 | 1280×800 | 225 | 0.141661 |

La imagen **no es negra**: muestra el panel Superior `TinyAlpine` (botones
rust/docker/opencode, reloj, `Apps`, `Persist`) y la ventana **foot** con el
texto real `TinyAlpine foot running on MangoWC`, `uname -a` y la salida de
`free -m` de dentro del guest. Fondo oscuro por diseño (`root_color=0x0b1017`).

---

## 7. Diferencias respecto a Sprint 5

- **Un único artefacto ISO** verificado en los tres modos (Sprint 5 no conseguía
  escritorio y su `root.sqfs` no tenía `udevd`).
- **`eudev`/`/sbin/udevd` presente** → libinput enumera dispositivos; MangoWC
  arranca y se mantiene vivo.
- **Applets de BusyBox relativos** → `grep/free/sync/poweroff/…` funcionan;
  desaparece el “Kernel panic” artificial post-`BOOT_TEXT_OK`.
- **Stage 2 fail-closed** ante marcador suelto; **guardas** contra symlinks
  intermedios; **errores combinados** en `run`+`release`.
- Arneses BIOS/UEFI más estrictos (`switch root complete` +
  `GLIBC_ISOLATED_PROBE_OK`).
- `run-desktop` cambia de layout para capturar la ventana foot completa.

---

## 8. Limitaciones honestas

- **Renderizado software:** MangoWC usa `WLR_RENDERER=pixman` con fallback Mesa
  `kms_swrast`; el log muestra avisos no fatales
  `egl: failed to create dri2 screen` / `EGL_BAD_DEVICE_EXT`. No hay GPU real en
  QEMU, así que la captura es por software.
- **Métrica de RAM normativa.** La métrica del presupuesto (§1.3, ≤130 MB) es la
  memoria del sistema en reposo reportada por `free -m` (`used`), que en la
  sesión de escritorio fue **79 MB** (`tb-serial-a.log:158-159`: `used=79`,
  `available=344`). El `VmRSS` por proceso no es comparable con ese presupuesto:
  suma páginas compartidas (bibliotecas, `swrast`) en cada proceso y, en el caso
  del compositor, incluye las asignaciones de `llvmpipe/swrast`; por eso
  `mango` muestra `VmRSS 145564 kB` (`tb-serial-a.log:153`) aunque el sistema
  completo use 79 MB. No se afirma que el compositor quepa por sí solo en
  130 MB de RSS; se afirma que el sistema en reposo usa 79 MB de memoria.
- La ventana foot se ve pequeña por defecto por el layout `tile` de MangoWC con
  una sola ventana; el arnés envía `SUPER+n` para pasar a un layout que la
  expande. Para la captura se usa esa interacción de teclado simulada por el
  monitor de QEMU (no se modifica la ISO).
- `run-desktop-512mb.sh` arranca el kernel/initramfs **extraídos** de la ISO y
  adjunta la ISO como `virtio-blk` de solo lectura (su cmdline por defecto es
  texto). Los bytes del kernel/initramfs coinciden con los de la ISO, pero el
  camino de arranque del escritorio no es El Torito/GRUB (eso ya lo cubren BIOS
  y UEFI sobre la misma ISO).
- El escritorio corresponde a una sesión **root** única; no se valida todavía
  multi-usuario, audio ni aceleración GPU.
