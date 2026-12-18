<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-STAGE-05.5-32MB-GRUB

Etapa 5.5: medición real del suelo de RAM del perfil Server, optimizaciones
seguras, verificación de Wi-Fi/Ethernet del portátil de referencia y
preparación de la instalación en GRUB junto a Debian / Loc-OS.

- Rama: `feat/stage-05.5-server-32mb-and-grub` (base `13ef398c`).
- Corrección posterior: rama
  `fix/stage-05.5-baremetal-init-sigsegv` (sobre `b95ced5`), ver sección 11.
  **ISO corregida vigente:**
  `7df38da43178343420d19f6b578542dcfda8955edb40a348fe58ddd3091289ca`
  (36 700 160 bytes); sustituye a la ISO histórica `c17cb1e1...` de las
  secciones 1–8.
- Licencia: `GPL-3.0-or-later` en todos los ficheros nuevos/modificados.
- Kernel de las pruebas: `6.18.67-tinyalpine` del artefacto CI del run
  `50241186612`; binarios Rust musl del mismo artefacto más los cambios de
  esta etapa compilados localmente con el toolchain musl del host
  (`rustc 1.85.0` + `rust-std` musl, `RUSTFLAGS='-C target-feature=+crt-static'`).

## 1. Escalera de arranque real (ISO de Etapa 5)

Arranque directo desde ISO (`-cdrom ... -boot d`), QEMU+KVM
(`-enable-kvm -cpu host -smp 1`), un QEMU a la vez bajo `timeout`, esperando
SSH por `hostfwd`. Kernel y módulos del CI (kernel completo, 210 módulos).

Escalera sobre la ISO de Etapa 5 (`07ea0438...`, run anterior):

| `-m` | Resultado | Detalle del log serie |
|---:|---|---|
| 32M | NO arranca | sin salida serie (el kernel no llega a consola) |
| 40M | NO arranca | sin salida serie |
| 44M | NO arranca | sin salida serie |
| 48M | NO arranca | `Kernel panic - not syncing: System is deadlocked on memory` al montar `root.sqfs` |
| 52M | NO (sin SSH) | rc.init arranca pero el OOM mata `rc.init`/`ip` |
| 56M | SÍ (marginal) | `DHCP_OK`, `SSHD_STARTED`; `MemAvailable 0 kB` en el run de partida; tras optimizar, SSH alcanzable con ~1.4 MB disponibles |
| 64M | SÍ (estable) | SSH y consola completas |

Conclusión de partida: **32 MB no es viable con el kernel completo de CI**;
el suelo real estaba entre 52 y 56 MB.

## 2. Optimizaciones aplicadas (seguras para Server)

1. **ZRAM primero** (ya ocurría antes de montar extensiones en `init`:
   `setup_zram()` se ejecuta antes de `load_extensions`/coldplug/overlay).
   Ahora además:
   - `vm.swappiness=100` y `vm.page-cluster=0` escritos justo después de
     activar zram y antes del pico de coldplug/overlay
     (`tune_memory_pressure()` en `core-rs/src/bin/init.rs`). `page-cluster=0`
     lee swap de a una página: el valor por defecto (8 páginas contiguas)
     falla por fragmentación en invitados pequeños ("deadlocked on memory").
   - **zram = RAM completa en invitados <128 MB** (antes la mitad), acotado
     por el máximo de 512 MB; en equipos mayores sigue siendo la mitad. A 48 MB
     la mitad (24 MB) se agotaba durante el arranque; con 48 MB de swap
     comprimido el pico cabe y 56 MB pasa a arrancar.
2. **Secuencialidad**: `init` monta `root/all-modules/firmware`, hace
   coldplug y overlay en orden; `rc.init` levanta `runsvdir`, red (DHCP) y
   `dropbear` de forma secuencial con `sv up` sobre `/run/service/<svc>`.
   No hay carreras de zstd/Slab superpuestas.
3. **Initramfs**: el kernel libera el `initrd` tras desempaquetarlo
   (`Freeing initrd memory: 1464K`) y `switch_root` mueve el root compuesto
   sobre `/`; el `rootfs` (ramfs) del initramfs queda como raíz no
   desmontable por diseño (documentado), pero sus datos ya no se usan.
4. **Bloque de SquashFS**: probado `-b 4096` frente a `131072` (4K vs 128K).
   Resultado: la ISO crece (root.sqfs 13.9 → 16.5 MB, ISO 38 MB) y el suelo
   no mejora (48 MB sigue sin arrancar, 56 MB sigue siendo el primer arranque
   con SSH), así que **se mantiene el bloque por defecto de 128 KB**.
5. **Duplicados initramfs/all-modules**: el initramfs lleva 12 módulos
   (libata, libahci, ahci, ata_piix, usbcore, usb-common, ehci-hcd, ehci-pci,
   xhci-hcd, xhci-pci, usb-storage, r8169) que también están en
   `all-modules.sqfs`. Son necesarios para ver el medio de arranque antes de
   montar las extensiones (no se pueden quitar sin romper el arranque desde
   USB/loopback); el initramfs comprimido pesa ~1.5 MB, por lo que el
   impacto en RAM es mínimo.

### Comparación de compresión de ZRAM

El kernel de CI trae **sólo el backend zstd** para zram
(`CONFIG_ZRAM_BACKEND_ZSTD=y`, `CONFIG_ZRAM_BACKEND_LZO/LZ4 is not set`;
`CONFIG_CRYPTO_ZSTD/LZ4 is not set`). Cambiar a `lz4`/`lzo-rle` exige
recompilar el kernel, y la política de esta etapa prohíbe compilar en local:
la comparación queda pendiente de un build en GitHub Actions. Con zstd el
sistema **sí arranca por debajo de 64 MB** (56 MB con SSH, 64 MB estable).

## 3. Escalera final (ISO de 5.5: zram completo, page-cluster=0, firmware del portátil)

> Nota: esta sección conserva la evidencia histórica de la ISO `c17cb1e1...`,
> que provocaba el pánico de PID 1 en el portátil sin UART real. La ISO
> corregida y su validación completa están en la sección 11.

ISO final local `c17cb1e1b8dc057d1a22c08477409a61c85ef9bf2aaf971b5e8bf29cd1573bac`
(35 MB, misma base CI + firmware `iwlwifi-105-6.ucode.zst` y `rtl_nic`):

| `-m` | Resultado | Datos del invitado |
|---:|---|---|
| 32M | NO | sin salida serie |
| 40M | NO | sin salida serie (comprobado también en el run final) |
| 48M | NO | `Kernel panic - not syncing: System is deadlocked on memory` |
| 56M | SÍ (marginal) | `MemTotal 30392 kB`, `MemAvailable 1488 kB`, `Slab 8776 kB`, `SUnreclaim 7952 kB`, `PageTables 820 kB`, swap 30 MB con 3.4 MB usados |
| 64M | SÍ (estable) | `MemTotal 38584 kB`, `MemAvailable 8256 kB`, `Slab 9092 kB`, `SUnreclaim 7944 kB`, `PageTables 928 kB`, swap 38 MB con 140 kB usados |
| 256M | SÍ | `MemTotal 232808 kB`, `free` usado 27.7 MB, `Slab 9124 kB` |

**Respuesta corta:** con el kernel completo de CI el mínimo estable es
**64 MB** (56 MB arranca pero con menos de 2 MB disponibles, frágil). 32 MB
reales no son alcanzables sin un kernel más pequeño (sección 6).

### Top de `/proc/slabinfo` (64 MB, arranque con red y SSH, ISO final)

```
kernfs_node_cache  13740  13740    136   30  1
vmap_area           1904   1904     72   56  1
kmalloc-8           1536   1536      8  512  1
kmalloc-16          1536   1536     16  256  1
dentry              1365   1365    192   21  1
kmalloc-64          1152   1152     64   64  1
lsm_inode_cache     1095   1095     56   73  1
kmalloc-32          1024   1024     32  128  1
kmalloc-96           672    672     96   42  1
kmalloc-512          560    560    512    8  1
zs_handle-zram0      512    512      8  512  1
kmalloc-cg-8         512    512      8  512  1
radix_tree_node      462    462    584   14  2
kmalloc-256          432    432    256   16  1
kmalloc-4k           408    408   4096    8  8
```

A 56 MB el top es el mismo salvo más presión de swap
(`zs_handle-zram0 1024`, `lsm_inode_cache 770/803`, `dentry 515/630`) y
`MemAvailable 1488 kB`. El mayor consumidor es `kernfs_node_cache`
(~1.8 MB, nodos de sysfs para los dispositivos PCI/USB que descubre el
kernel) seguido de `SUnreclaim` (~7.9 MB) de estructuras del kernel
(`vmap_area`, dentries, inodos). El `Slab` total (~9 MB) es el suelo que
impone el kernel completo, no las extensiones (que son loop+SquashFS de
sólo lectura).

## 4. Hardware de red del portátil de referencia (sólo lectura)

- **Ethernet**: Realtek RTL8111/8168/8211/8411 PCIe Gigabit
  (`10ec:8168`), driver `r8169`, firmware `rtl_nic/rtl8168*.fw`.
- **Wi-Fi**: Intel Centrino Wireless-N 105 (`8086:0894`, subsistema
  `8086:0022`), driver `iwlwifi` (+`iwldvm`/`iwlmvm`), firmware
  `iwlwifi-105-6.ucode`.
- **Partición de arranque**: `/dev/sda1` (ext4, raíz montada) con UUID
  **`6e0a5834-e71a-41fb-822c-d4bd915d5c7d`** (leído de `findmnt`/`lsblk`, no
  truncado).

### Presencia en la ISO

| Elemento | Dónde | Estado |
|---|---|---|
| `r8169.ko.zst` | `all-modules.sqfs` | presente |
| `iwlwifi.ko.zst`, `iwlmvm.ko.zst`, `iwldvm.ko.zst` | `all-modules.sqfs` | presentes |
| `rtl_nic/rtl8168*.fw.zst` (13 ficheros) | `firmware.sqfs` | presentes |
| `iwlwifi-105-6.ucode.zst` | `firmware.sqfs` | presente vía `--firmware-extra` |

`linux-firmware-other` de v3.22 incluye los 166 ficheros iwlwifi (firmware
de 83 MB en la ISO). Para no engordar la imagen se añadió
`--firmware-extra DIR` a `build-unified-iso.sh`: copia sólo los ficheros que
se le pasen dentro de `firmware.sqfs`. El fichero exacto del portátil
(`iwlwifi-105-6.ucode.zst`, 213898 bytes) se obtiene de
`linux-firmware-other=20250509-r0` y la ISO final vuelve a 35 MB.

Comprobado en el invitado: `/lib/firmware/iwlwifi-105-6.ucode.zst` y 13
`rtl8168*` presentes; drivers `iwlwifi`/`iwlmvm`/`r8169` en el árbol.
`tiny-net detect` responde rc=0 sin hardware Wi-Fi (`wifi: none`) y detecta
`wlan0` como `wifi mac80211_hwsim` cuando se crea una interfaz inalámbrica
real con `mac80211_hwsim`. `tiny-net wifi scan` sin interfaz devuelve rc=3
con mensaje claro (no se bloquea). No existe NIC Wi-Fi emulable en QEMU; la
prueba con hardware real requiere el portátil.

En perfil Server se añadió el flag opcional **`tinyalpine.wifi=1`**: ejecuta
`wifi_setup` (driver por modalias, rfkill, firmware, wpa_supplicant si hay
config) sin cambiar el modo mínimo por defecto (`WIFI_DISABLED: mode=server`).

## 5. Arranque desde ISO en ext4 (loopback)

`init-media.sh` sigue soportando `iso_uuid=<UUID> iso_file=/ruta/iso`:
monta la partición en `/host`, hace `losetup -r` del ISO y monta ISO9660 en
`/media`, reintentando hasta 60 veces. Verificado en QEMU con un disco crudo
ext4 (MBR + partición con la ISO en `/boot/tinyalpine/tinyalpine.iso`, sin
`-cdrom`):

```
tinyalpine: iso_file=/boot/tinyalpine/tinyalpine.iso via /dev/loop0 (/dev/vda1)
/dev/loop0: [65025]:15 (/host/boot/tinyalpine/tinyalpine.iso)
SSHD_STARTED
LOOPBACK_BOOT_OK
```

(El camino necesita además los `tinyalpine.ext=` en la cmdline, que la ISO de
GRUB ya hornea en su propio `grub.cfg`; la plantilla de 40_custom los incluye.)

## 6. Por qué 32 MB reales no son alcanzables con este kernel

A 48 MB el kernel mismo hace panic antes de completar el montaje de la
primera extensión; a 56 MB `MemAvailable` queda por debajo de 2 MB. El
`Slab` (~9 MB) y `SUnreclaim` (~8 MB) del kernel completo (1606 opciones
`=y`, incl. drm, fb, netfilter, 9p, cgroups/memcg, x2apic, etc.) imponen el
suelo. Bajar a 32 MB exige un kernel Server reducido (sin drm/fb/audio,
menos familias de red, menos drivers `=y`) compilado en GitHub Actions, lo
cual queda fuera del alcance seguro de esta etapa sin arriesgar la
compatibilidad del kernel completo que usa la edición certificada.

## 7. Instalación en GRUB (preparada, no aplicada)

Se prepararon (sin tocar el sistema instalado todavía):

- `scripts/grub/40_custom.tinyalpine.template`: tres entradas
  `TinyAlpine Server — Minimo (32MB test / Ethernet)`,
  `... Con Wi-Fi Autodetect` (`tinyalpine.wifi=1`) y
  `... Debug / Consola (loglevel=7)`, todas con `loopback` sobre
  `/boot/tinyalpine/tinyalpine.iso`, UUID `@BOOT_UUID@` y `iso_uuid`/`iso_file`.
- `scripts/grub/install-tinyalpine-grub.sh`: respalda `/etc/default/grub`,
  `/etc/grub.d/40_custom`, `/boot/grub/grub.cfg` y `/boot/tinyalpine/` en
  `/root/grub-backup-stage55/`; copia la ISO y extrae `bzImage`/`initrd.img`
  con `xorriso` (sin `dd` ni particiones); reemplaza **sólo** los
  `menuentry "TinyAlpine...` (bloque marcado `# BEGIN/END tinyalpine`) de
  `40_custom`; fija `GRUB_TIMEOUT_STYLE=menu` y
  `GRUB_TIMEOUT=10`; ejecuta `update-grub` y `grub-script-check`.

Pendiente de confirmación del usuario y contraseña de `sudo`: en esta sesión
`sudo -n true` falla (`a password is required`). El script no escribe
contraseñas en ningún fichero.

## 8. Código y validación

Pruebas del host (estado final de la corrección; ver sección 11):
- `cargo test --target x86_64-unknown-linux-gnu --bin init` → 21 passed
  (15 en el módulo de tests de `init.rs` más 6 del `coldplug` incluido;
  cubre el caso de zram a 64 MB = RAM completa, el de specs de persistencia
  vacías/traversal y el de consola preferida).
- `bash -n`/`sh -n` limpios en `init.rs`-scripts tocados, `rc.init`,
  `assemble-guest-root.sh`, `build-unified-iso.sh`, `boot-ladder-*.sh`,
  `install-tinyalpine-grub.sh`.

Evidencia: `/home/usb/tmp/stage055/evidence/ladder-*` (escaleras),
`wifi-guest.txt`, `wifi2-guest.txt`, `loopboot/result.txt`, `build-opt*.log`.

## 9. Limitaciones honestas

- 32 MB reales **no** se logran con el kernel completo; mínimo estable 64 MB
  (56 MB marginal). Se documenta, no se finge.
- La comparación zstd vs lz4/lzo-rle no se pudo ejecutar: el kernel sólo
  compila zstd para zram y recompilar está prohibido en local.
- Wi-Fi real no se puede probar en QEMU (no hay NIC Wi-Fi emulada); se
  verificó driver, firmware, `tiny-net detect` y una interfaz inalámbrica real
  con `mac80211_hwsim`.
- `/dev/sdb` (lector Multi-Card) no tiene partición montada y reporta tamaño
  0; no hay `sdb1` con UUID que leer. La partición de arranque real es
  `/dev/sda1` (`6e0a5834-...`). Si el usuario se refería a otra unidad, debe
  conectarla/montarla para leer su UUID exacto.
- La instalación en GRUB no se aplicó: falta la confirmación del usuario y la
  contraseña de `sudo`.

## 10. Revisión

- Revisor independiente con `opunl/deepseek-v4.1-flash-free` sobre la rama:
  verdictos sucesivos `APPROVED-WITH-NITS` (4a21988), `APPROVED-WITH-NITS`
  (a58b712), `APPROVED-WITH-NITS` (be9520a) y **`APPROVED`** (d392eab) tras
  corregir todos los NITs: slabinfo/meminfo de la ISO final
  (`ladder-final3`), fila 40M, aclaración de los 20 tests (14 init + 6
  coldplug), zram a 128 MiB documentado, sysctls con log, `wifi=1` como
  token completo, defaults y limpieza por PID en los scripts de escalera,
  `--firmware-extra` validado y canonicalizado, e instalador GRUB
  idempotente con backups prístinos y bloque BEGIN/END.
- Revisión completa en `docs/reports/REVIEW-feat-stage-05.5-server-32mb-and-grub.md`.

## 11. Corrección del pánico de PID 1 sin UART real (rama `fix/stage-05.5-baremetal-init-sigsegv`)

### 11.1 Causa raíz

En el portátil de referencia no hay UART real: `/dev/ttyS0` existe (nodo
plataforma `serial8250`), pero `/proc/tty/driver/serial` lo reporta como
`uart:unknown` y cualquier escritura en `/dev/ttyS0` devuelve `EIO`. La cmdline
`console=tty0 console=ttyS0,115200` deja `ttyS0` como **consola preferida**
(el último `console=`), de modo que `/dev/console` apunta a `ttyS0`.

`init` (PID 1) hereda stdout/stderr de `/dev/console`. `coldplug::info` y
`coldplug::warn` usaban `println!`/`eprintln!`, que en Rust entran en pánico
si la escritura falla. El primer mensaje de coldplug (justo después de montar
`firmware.sqfs`) devolvía `EIO` y disparaba el pánico. Con el perfil
`panic = "abort"` y el binario musl static-pie, el camino de abort ejecuta un
`hlt` en ring 3 (`0f 05 <f4>` tras `syscall` 200 `tkill` y `rt_sigprocmask`
bloqueando SIGABRT), lo que produce un `#GP` → SIGSEGV → el kernel mata a PID 1:

```text
tinyalpine-init: mounted /ext/firmware.sqfs on /run/tinyalpine/lower/02-firmware via /dev/loop3
traps: init[1] general protection fault ip:7f1231e8e7e0 sp:7ffd995b2000 error:0 in init[667e0,7f1231e2f000+68000]
Kernel panic - not syncing: Attempted to kill init! exitcode=0x0000000b
```

Reproducido en QEMU+KVM con la ISO histórica y el arranque real por GRUB/ext4
(sección 5): el fallo exige **ausencia de UART (`-serial none`) y exactamente
el orden `console=tty0 console=ttyS0,115200`**. Con `console=tty0` solo, con el
orden invertido o con `-serial file:...` arranca bien (el puerto serie tapa el
error). El volcado de RAM del invitado que contiene la traza está resumido en
`/home/usb/tmp/stage055/evidence/fix/repro-panic-ram-extract.txt`.

### 11.2 Cambios

- `core-rs/src/bin/init.rs`:
  - `klog()` ya no usa `Mutex` global ni `print!`/`println!`/`eprintln!`:
    escribe con `log_to()` (apertura + escritura best-effort, errores
    ignorados) en `/dev/tty0` (línea plana visible en pantalla), en
    `/dev/console` solo si la consola preferida (último `console=`) no es
    `tty0` (conserva los marcadores en el log serie cuando hay UART real; en
    el portátil el `EIO` se ignora) y en `/dev/kmsg` con `<nivel>`.
  - `init_step()` añade diagnósticos durables `[INIT-STEP] ...` antes y
    después de: montajes tempranos, parseo de cmdline, zram, cada extensión
    SquashFS, extensions, `tune-memory`, coldplug, overlay, `switch-root`
    (inicio, montajes movidos, dispositivos montados, chroot listo, fin),
    stage2 y `exec` de `/etc/tinyalpine/rc.init`.
  - `main()` instala un panic hook que escribe `PANIC: ...` por el logger
    fallible; `coldplug::info`/`warn` se enrutan a `super::info`/`warn`.
  - `preferred_console()` y test unitario del orden de `console=`.
- `scripts/sprint4-boot/rc.init`: `setup_console()` siempre puede usar
  `/dev/tty0`; solo añade `/dev/ttyS0` al `tee` si una escritura de prueba
  (`timeout 1`) tiene éxito; si no hay FIFO cae a `exec >/dev/tty0`.
- `scripts/grub/40_custom.tinyalpine.template`: añadido
  `printk.devkmsg=on` a las tres entradas y `panic=0` a la entrada
  **Debug / Consola** (las otras dos mantienen `panic=-1`).
- `iso-builder/build-iso.sh` y `iso-builder/README.md`: `printk.devkmsg=on`
  en la cmdline generada por la ISO.

### 11.3 ISO corregida

Construida con el mismo kernel CI (`6.18.67-tinyalpine`, run `50241186612`),
busybox, binarios core/desktop del CI (con `init` local sustituido en un
directorio staging `core-local` para que `/sbin/init` dentro de `root.sqfs`
sea también el binario corregido), firmware extra del portátil y
`--cmdline-extra "tinyalpine.mode=server"`:

- ISO: `tinyalpine-server-x86_64.iso`, **36 700 160 bytes**,
  SHA-256 **`7df38da43178343420d19f6b578542dcfda8955edb40a348fe58ddd3091289ca`**
  (`/home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso`).
- binario `init` (`/usr/lib/tinyalpine/init` en el initramfs medium y
  `/sbin/init` en `root.sqfs`):
  `5efaf53902d4c66026f162cb5baf34222989cdd6bab7bdf8ab30864c2b9c82d1`
  (563 408 bytes, static-pie musl, 0 `NEEDED`, 0 instrucciones AVX).
- `root.sqfs`: `0486e90c1c02c2b4ebf308af5ea095df11f0b7685ecaa0449a7bdd3a92c0b97f`
  (13 606 912 bytes).
- Cmdline interna de la ISO:
  `console=tty0 console=ttyS0,115200 loglevel=4 panic=-1 zswap.enabled=0 printk.devkmsg=on tinyalpine.ext=/ext/root.sqfs tinyalpine.ext=/ext/all-modules.sqfs tinyalpine.ext=/ext/firmware.sqfs tinyalpine.mode=server`.
- Log de build: `/home/usb/tmp/stage055/evidence/build-stage055-fix6.log`.

### 11.4 Validación final

Pruebas de host: `cargo test --manifest-path core-rs/Cargo.toml --target
x86_64-unknown-linux-gnu --bin init` → **21 passed** (15 init + 6 coldplug);
`cargo build --release --target x86_64-unknown-linux-musl --bin init` →
static-pie sin `NEEDED` ni AVX; `iso-builder/tests/run-tests.sh` → 3 suites
(22+11+11 checks) OK; `scripts/sprint7/test-no-secrets.sh` → clean; `bash -n
scripts/sprint4-boot/rc.init iso-builder/build-iso.sh` OK; `git diff --check`
limpio.

Arranque real por GRUB/ext4 (`iso_uuid=6e0a5834-e71a-41fb-822c-d4bd915d5c7d`,
`iso_file=/boot/tinyalpine/tinyalpine.iso`, plantilla final, sin `-kernel` ni
`-initrd` externos; un QEMU a la vez bajo `timeout`; `-machine pc -enable-kvm
-cpu SandyBridge -smp 2`):

| Prueba | `-m` | Serie | Resultado |
|---|---:|---|---|
| Entrada Mínimo | 1750 | `-serial none` (sin UART, igual que el portátil) | **SSH OK**; 26 `[INIT-STEP]` en dmesg; `uart:unknown`; escritura `ttyS0` rc=1; `tee /dev/tty0`; zram0 536 870 912 B; `free -m`: total 1695, usada 29, disponible 1640; `Attempted to kill init`=0 |
| Entrada Mínimo | 1750 | `-serial file` | **SSH OK**; 28 `[INIT-STEP]` en el log serie (26 en dmesg del invitado); `BOOT_TEXT_OK`, `CONSOLE_SHELL_READY`; escritura `ttyS0` rc=0 |
| Entrada Mínimo | 64 | `-serial none` | **SSH OK**; `MemTotal 38400`, `MemAvailable 5680`, `Slab 9984`; zram0 39 321 600 B; swap 38 396 KiB (1396 usados); panic=0 |
| Entrada Mínimo | 256 | `-serial none` | **SSH OK**; `MemTotal 232624`, `MemAvailable 194024`, `Slab 10180`; zram0 119 103 488 B; swap 116 308 KiB (0 usados); panic=0 |
| Entrada Wi-Fi (`tinyalpine.wifi=1`) | 1750 | `-serial none` | **SSH OK**; cmdline con `tinyalpine.mode=server tinyalpine.wifi=1`; panic=0; con serie: `BOOT_MODE=server`, `WIFI_MODALIASES`, `WIFI_DRIVER_MATCH/LOADED virtio_pci`, `WIFI_NO_IFACE`, `BOOT_TEXT_OK`, `CONSOLE_SHELL_READY` |
| Entrada Debug / Consola | 1750 | `-serial none` | **SSH OK**; cmdline `loglevel=7 panic=0 ... tinyalpine.shell=1`; panic=0; con serie: `BOOT_TEXT_OK`, `CONSOLE_SHELL_READY` |

Evidencia en `/home/usb/tmp/stage055/evidence/fix/`: `final-min-noserial-guest.txt`,
`final-min-serial-guest.txt`, `final-min-serial-serial.log`,
`final-m64-guest.txt`, `final-m256-guest.txt`, `final-wifi2-guest.txt`,
`final-wifi2-serial.log`, `final-debug2-guest.txt`,
`final-debug2-serial.log`, `repro-panic-ram-extract.txt`.

Escalera directa de ISO (`scripts/boot-ladder-qemu.sh`, q35, `-serial file`,
misma metodología que la escalera histórica):

| `-m` | Resultado | Datos del invitado |
|---:|---|---|
| 32M | NO | sin salida serie |
| 40M | NO | sin salida serie |
| 48M | NO | `Kernel panic - not syncing: System is deadlocked on memory` |
| 56M | SÍ (marginal) | SSH OK; `MemTotal 30392`, `MemAvailable 0`, `Slab 8768`; zram0 31 121 408 B; swap 30 388 KiB (3544 usados) |
| 64M | SÍ (estable) | SSH OK; `MemTotal 38580`, `MemAvailable 6236`, `Slab 9100`; zram0 39 505 920 B; swap 38 576 KiB (180 usados) |
| 256M | SÍ | SSH OK; `MemTotal 232808`, `MemAvailable 196748`, `Slab 9104`; zram0 119 197 696 B; swap 116 400 KiB (0 usados) |

Evidencia: `/home/usb/tmp/stage055/evidence/fix/ladder-final/`.

### 11.5 Nota honesta sobre el log zram del portátil

El log previo del portátil mencionaba `zram1` y `1848576` sectores, lo que no
coincide con el comportamiento de la ISO instalada `c17cb1e1...` en QEMU
(`zram0`, tamaño limitado a 512 MiB en equipos de 1.7 GiB) ni con el código
de esta rama. Esa evidencia podría proceder de una entrada/ISO antigua
(las entradas legacy sin marcar se eliminan con el instalador desde `b95ced5`).
La causa del pánico está confirmada de forma independiente por la traza y la
reproducción exacta sin UART; la confirmación final en el portátil del usuario
sigue pendiente.

### 11.6 Instalación pendiente en el portátil

No se ha ejecutado la instalación en GRUB del host (requiere `sudo` y
confirmación del usuario). Comando previsto, sin `dd` ni cambios de
particiones, con backups en `/root/grub-backup-stage55/` y reemplazando solo
el bloque `TinyAlpine`:

```sh
sudo scripts/grub/install-tinyalpine-grub.sh \
  /home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso \
  scripts/grub/40_custom.tinyalpine.template
```

SHA-256 que debe mostrar la instalación:
`7df38da43178343420d19f6b578542dcfda8955edb40a348fe58ddd3091289ca`.
No fusionar con `main` hasta que el usuario confirme el arranque real.

### 11.7 Revisión

Revisión independiente de la corrección registrada en
`docs/reports/REVIEW-feat-stage-05.5-server-32mb-and-grub.md` (modelo
`openkodo/deepseek-v4.1-flash-1214`): **APPROVED-WITH-NITS** sobre `f815dd1`,
sin bloqueantes. Los NITs 1 y 2 (cifra `free -m` y ruta exacta del binario
`init`) quedan corregidos en el commit de registro; el NIT 3 queda como mejora
menor opcional: los dos marcadores intermedios de `switch_root`
(`mounts moved`/`devices mounted`) no llegan a `/dev/kmsg` en el breve tramo
en que `/dev` ya se movió a `/newroot/dev`, aunque los marcadores clave
`switch-root begin/chroot ready/done` sí sobreviven.
