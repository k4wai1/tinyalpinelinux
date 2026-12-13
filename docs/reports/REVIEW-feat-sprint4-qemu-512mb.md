<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint4-qemu-512mb` (base `main` f010500)

- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-13
- **Rama auditada:** `feat/sprint4-qemu-512mb` (worktree
  `/home/usb/tinyalpine-worktrees/feat-sprint4-qemu-512mb`)
- **Commits auditados:** `4dac21c`, `8769f72`, `b17d231`, `3c2bea7`
- **Veredicto:** **APPROVED-WITH-NITS**

---

## 1. Alcance y método

Auditoría de los 4 commits de `main..HEAD` (10 archivos, +823/−19), lectura de
los artefactos de evidencia en `/home/usb/tmp/sprint4/` (solo lectura) y
verificación de hashes/tamaños con `sha256sum`, `stat`, `file`, `identify` e
inspección visual de la captura PNG. **No se reejecutó QEMU**: el host tenía
`MemAvailable` ≈ 760 MB (`free -m`: 1740 total / 979 used / 760 available) y un
segundo invitado de 512 MB supondría riesgo de OOM del host. La evidencia
existente se considera suficiente y fue corroborada de forma independiente
(capítulo 3).

No se modificó código ni informes del builder. Única escritura: este archivo.

---

## 2. Checklist de veracidad del arranque a 512 MB

| Comprobación | Evidencia | Resultado |
|---|---|---|
| Kernel arranca sin panic | `evidence/ta-serial-a.log:2-17`, `tb-serial-a.log:2-17`; sin `Kernel panic`/`BUG:`; ambas sesiones terminan por apagado | ✅ |
| Init Rust pasa a stage2 | `ta-serial-a.log:14-17`: `switch root complete` → `exec real init /sbin/init` → `TinyAlpine init stage2` → `exec stage2 init /etc/tinyalpine/rc.init` | ✅ |
| ZRAM zstd temprano | `ta-serial-a.log:3-5`: `zram1 comp_algorithm: [zstd]`, swap 124993536 B; `ta-serial-a.log:31` y `tb-serial-a.log:31`: `/dev/zram1 zstd … [SWAP]` | ✅ |
| tmpfs y overlay | `ta-serial-a.log:23-28`: `tmpfs /run`, `/tmp`, `/dev/shm`; `/dev/loop0` squashfs como `lowerdir`; `overlay on /` | ✅ |
| `tiny-sys`/`persist`/`apk`/`net` ejecutados | `ta-serial-a.log:45-63` y `tb-serial-a.log:49-67` (las cuatro utilidades con salida real; `tiny-net` informa `iw` ausente, declarado) | ✅ |
| Montaje SquashFS efímero real | `ta-serial-a.log:41-44` y `tb-serial-a.log:45-48`: `loop device: /dev/loop1`, `LOOP_SQUASHFS_OK`; implementación en `scripts/sprint4-boot/rc.init:30-41` | ✅ |
| Poweroff limpio (ETAPA A) | `ta-serial-a.log:66`: `[2.703610] reboot: Power down`; `rc.init:147-152` (`BOOT_TEXT_OK`, `sync`, `poweroff -f`) | ✅ |
| DRM/KMS + evdev + seatd | `tb-serial-a.log:41-44` (`card0`, `renderD128`), `:76-83` (`event0..event4`), `:117-121` (seat0, cliente pid 112); `rc.init:60-83` | ✅ |
| MangoWC, foot, `DESKTOP_READY` | `tb-serial-a.log:88` (`foot pid 281 alive`), `:105-115` (`session.log`, `WAYLAND_DISPLAY=wayland-0`), `:130` (`DESKTOP_READY`); `rc.init:90-138` | ✅ |
| Cabe en 512 MB | `ta-serial-a.log:32-35`: Mem 477 total / 21 used / 445 free / 444 available, Swap 119/0/119; `tb-serial-a.log:126-129`: 477 / 72 / 48 / 353 available. Sin OOM ni swap usado | ✅ |
| Captura no negra con panel/foot | `evidence/tb-shot-01.png`: PNG 1280×800, 8-bit colormap, 222 colores, `mean=0.0709433` (coincide con `REPORT-012:250`); inspección visual: barra `tiny-panel` (logo, `rust`/`docker`/`opencode`, `TinyAlpine desktop`, `Apps`, `Persist`) y ventana `foot` con `TinyAlpine foot running on MangoWC` + `uname -a`. `tb-shot-02.png` idéntica (6635 B, mismas métricas) | ✅ |
| Hashes/tamaños vs REPORT-012 | ISO 119537664 B sha `4867fbc9…865e1` = `REPORT-012:43`; root.sqfs 104042496 B sha `10c4ebca…9709a` = `:41`; bzImage 8238080 B `4fbaf3bc…87b8e` = `:38`; init 465136 B `520db001…6e4` = `:39`; busybox 1034152 B `f4da8975…a063` = `:40`; initramfs 1061913 B `cda6212b…530` = `:42` | ✅ |

Lectura de los logs: la secuencia es coherente de principio a fin. El init
Rust monta zram zstd **antes** de componer el overlay (evitando copiar ~100 MB
a RAM), mueve `/proc /sys /dev /run /tmp` al nuevo root, hace `mount --move
/newroot /` + `chroot(".")` y ejecuta el mismo binario, que detecta el marcador
y entra en stage2. En ETAPA B el compositor cae a `kms_swrast`
(`tb-serial-a.log:108-114`) y aun así compone el escritorio; los VmRSS altos
(`mango` 145 MB, `:123`) son páginas compartidas/file-backed — el `used` real
del sistema es 72 MB y `available` 353 MB, dentro del presupuesto de 130 MB en
reposo (18–21 MB medidos). No hay líneas de OOM killer en ningún log.

---

## 3. Corrección de los fixes

1. **`switch_root` (`core-rs/src/bin/init.rs:791-829`).** `MS_REC|MS_PRIVATE`
   sobre `/` (`:797-803`) es la secuencia estándar para permitir `MS_MOVE`
   desde un padre compartido; `mount --move /newroot /` + `chroot(".")`
   (`:810-824`) es correcta para un initramfs `rootfs` (no `pivot_root`-able),
   con `pivot_root` conservado como fallback (`:811-817`). `move_mounts`
   (`:743-755`) traslada los pseudofs al nuevo root antes del move, de modo
   que `/proc`, `/sys`, `/dev`, `/run`, `/tmp` quedan accesibles tras el
   `chroot`. El marcador se escribe **después** del chroot (`:825`), sobre el
   `/run` tmpfs nuevo; `run():846-848` lo detecta y `stage2():832-843` ejecuta
   `/etc/tinyalpine/rc.init`. No se deja el root mal montado (logs confirman
   overlay en `/` y squashfs como lower). Sin bypass observable en el arranque
   probado; ver NIT-3.
2. **Kernel config (`kernel/configs/tinyalpine.config:117-120, 146-155`).**
   ISO9660/FAT/VFAT/MSDOS, VIRTIO_NET, DRM_VIRTIO_GPU, VIRTIO_INPUT,
   INPUT_KEYBOARD/MOUSE, DRM_FBDEV_EMULATION, FB y HW_RANDOM_VIRTIO como
   built-in. Coherente con el modo `--medium` (la ISO se monta desde
   initramfs sin módulos) y con el arranque de escritorio virtio. El bzImage
   resultante (8,2 MB) no es bloat grave: el consumo real en reposo es 18–21 MB
   y no se pilean glibc/GTK/Qt/systemd en la base. `CONFIG_ATA=m` /
   `SATA_AHCI=m` / `ATA_PIIX=m` (`:160-162`) permanecen como módulos y la
   limitación del `-cdrom` está declarada (`REPORT-012:297-304`,
   `scripts/sprint4-boot/README.md:70-79`).
3. **`kernel/build.sh:408-417`.** Lee el release efectivo de
   `include/config/kernel.release` (con `CONFIG_LOCALVERSION="-tinyalpine"`,
   verificado en el árbol de build) y lo usa para `modules.dep`/depmod con
   guarda de existencia. Correcto; corrige el fallo silencioso de `depmod` con
   `$VERSION` sin sufijo.
4. **`desktop/mangowc/config.conf:110`.** `bind=SUPER,Tab,toggleworkspaceoverview,all`
   corrige el parsing de mods/tecla/dispatch; coincide con el síntoma y el fix
   descritos en `REPORT-012:285-288`; no aparecen errores `Unknown key`/`
   Unknown dispatch` en los logs de sesión.

---

## 4. Scripts y checklist general

- **Seguridad de scripts:** `rc.init` no contiene secretos ni apagados
  inesperados: `poweroff -f` solo en la rama de consola (`:147-152`); en la
  rama desktop el bucle `while :; do sleep 3600` (`:146`) mantiene la sesión
  hasta que el arnés detiene QEMU. Los harnesses usan `-enable-kvm`, `-m 512`
  y `timeout`/monitor con `quit` (`run-text-512mb.sh:26-34`,
  `run-desktop-512mb.sh:22-54`). Único `rm -rf` del dominio:
  `assemble-guest-root.sh:26` — ver NIT-1.
- **Reflejo de lo ejecutado:** los comandos de `run-text-512mb.sh:26-32` y
  `run-desktop-512mb.sh:22-29` coinciden con `REPORT-012:120-129` y
  `:185-195` (mismo `-append`, misma ISO como virtio-blk, `-vga virtio` y
  dispositivos de entrada en ETAPA B).
- **Licencia:** los 10 archivos modificados/nuevos llevan
  `SPDX-License-Identifier: GPL-3.0-or-later` en las primeras líneas (p. ej.
  `core-rs/src/bin/init.rs:1`, `scripts/sprint4-boot/rc.init:2`,
  `docs/reports/REPORT-012-qemu-512mb-boot.md:1`). `Cargo.lock` no fue
  tocado. No se incorporaron dependencias GPL-incompatibles en el código del
  dominio.
- **RAM/almacenamiento:** ZRAM zstd desde el init temprano (`init.rs:854-858`),
  root SquashFS montado en solo lectura vía loopback + overlay (no se
  descomprimen `.apk` en `/`), ISO en modo `--medium` para no copiar 100 MB a
  RAM (`README.md:30-34`). Sin bloatware en base.
- **Higiene Git:** `git ls-files` no contiene ISO, sqfs, cpio, zst, kernels,
  busybox ni binarios >1 MB; `git status` limpio; los 4 commits llevan
  `Agent-Role: builder` / `Agent-Model: deepseek` / `Review-Status: PENDING`
  (correcto: el reviewer añade los suyos en su propio commit). Rutas todas
  dentro de `core-rs/`, `desktop/`, `kernel/`, `scripts/sprint4-boot/` y
  `docs/reports/REPORT-012`.
- **Veracidad de REPORT-012:** hashes, tamaños, `free -m`, `zramctl`, captura,
  seis fixes y limitaciones (ATA=m, `kms_swrast`, sin estrés, captura headless,
  group `render` desconocido, `iw` ausente) corresponden a lo observado en
  los artefactos. Único matiz menor: NIT-2.

---

## 5. Hallazgos por severidad

### BLOCKED
Ninguno. No hay violación GPLv3, fallo de compilación musl (el `init` musl
está construido y su hash verificado), kernel panic/fallo de arranque
(evidenciado lo contrario) ni exceso grave de RAM/OOM (72 MB `used` con
escritorio, 353 MB `available`, swap sin usar).

### NITs (no bloqueantes)

- **NIT-1 — `rm -rf` sin guarda en `scripts/sprint4-boot/assemble-guest-root.sh:26`.**
  `rm -rf "$GR"` con `GR=${TINYALPINE_GUEST_ROOT:-$W/guest-root}`: una
  variable de entorno mal definida (p. ej. `TINYALPINE_GUEST_ROOT=/`) podría
  borrar un árbol ajeno. Sugerencia: rechazar `GR` vacío, `/` o que no termine
  en `guest-root`, o usar un directorio temporal dentro de `$W`.
- **NIT-2 — el arnés desktop no acota el proceso QEMU y el report afirma un
  código de salida no comprobado.** `run-desktop-512mb.sh:22` lanza QEMU sin
  `timeout` (solo el bucle de espera tiene límite) y `:51-54` depende de
  `nc`/`kill`; si el arnés se interrumpe puede quedar un invitado de 512 MB
  huérfano. `run-text-512mb.sh:32` usa `|| true` y no verifica el código de
  QEMU, mientras `REPORT-012:173` afirma "código 0 (poweroff limpio)"; el
  apagado limpio sí está evidenciado por `ta-serial-a.log:66`, pero conviene
  hacer que el script capture/afirme el exit status.
- **NIT-3 — marcador de stage2 sin estado autenticado
  (`core-rs/src/bin/init.rs:846-848`).** La decisión de saltar la composición
  del root depende solo de que exista `/run/tinyalpine/booted`. En el arranque
  verificado `/run` es tmpfs efímero y el marcador lo escribe el propio init
  tras el chroot (`:825`), así que no es explotable hoy; si `/run` llegara a
  persistir o se reutilizara un root, podría omitirse el montaje. Sugerencia:
  pasar un argumento/variable de entorno explícita al re-ejecutar
  `/sbin/init`, o comprobar que el overlay está montado antes de aceptar el
  marcador.
- **NIT-4 — avisos no fatales ya declarados.** `udevd: specified group
  'render' unknown` (`tb-serial-a.log:69-70`) y los `eglQueryDeviceStringEXT`
  (`tb-serial-a.log:113-114`) ensucian la consola; `REPORT-012:305-311` los
  documenta. Crear el grupo `render` o ajustar `udev` los eliminaría en el
  futuro.

---

## 6. Veredicto

**APPROVED-WITH-NITS.** El arranque real a 512 MB está evidenciado de extremo
a extremo (init Rust → stage2 → overlay/zram → herramientas → SquashFS
efímero → apagado limpio; y DRM/evdev/seatd → MangoWC + foot →
`DESKTOP_READY` con captura no negra 1280×800). Los hashes/tamaños coinciden
con REPORT-012, el sistema cabe holgadamente en 512 MB y no hay violaciones
de licencia, compilación ni higiene Git. Los cuatro NITs son mejoras de
robustez y documentación que no frenan la integración; encolarlos como tareas
futuras.
