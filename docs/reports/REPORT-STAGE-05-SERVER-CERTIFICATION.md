<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-STAGE-05-SERVER-CERTIFICATION

Etapa 5: edición **Server** certificada de TinyAlpine con <32 MB de RAM en
reposo (red + SSH), kernel completo de CI con Bluetooth/UVC modulares,
ISO híbrida BIOS+UEFI y validación E2E real en QEMU+KVM.

- Rama: `feat/stage-05-server-release-e2e` (merge de Etapa 4 `2b036e2`).
- Commits: `da55dbf`, `1265b90`, `e0a8efe`, `8878493`, `e7800b7`, `5aa139d`,
  `7c0cc99`, `32d4e50` (cierre de NITs del revisor) y el commit final de
  documentación/revisión.
- CI: GitHub Actions `build-artifacts.yml`, run `50241186612` sobre
  `32d4e50` (kernel, musl binaries, MangoWC, ISO unificada y job
  `iso-server` en verde).
- Kernel: `6.18.67-tinyalpine` del artefacto CI (210 módulos `.ko.zst`,
  `bzImage` SHA-256 `5e7417899fd2d1c61543d8b2cb4b253ffbc7cdfb6cd95378e42754d49ab4c55e`,
  tarball `9e78fbdd054132ed74ac145283239a6a6ed72ea773ffe0455f354dc47a580e3e`).
- Binarios estáticos musl (`x86_64-alpine-linux-musl`, `RUSTFLAGS='-C
  target-feature=+crt-static'`): `init`, `tiny-apk`, `tiny-net`, `tiny-sys`,
  `tiny-persist`, `tiny-mod-trigger`, todos `ELF 64-bit LSB pie executable,
  static-pie linked`, `INTERP: none`, `NEEDED: none`
  (`/home/usb/tmp/stage05/evidence/static-binaries.txt`). SHA-256 de `init`
  final: `fe2d906082664d6ee0bd99bab3982e9af12773e78a7325f389dc2ea743fa4a64`.

## 1. Kernel con Bluetooth y UVC bajo demanda

`kernel/configs/tinyalpine.config` añade, como módulos (`=m`):

- Bluetooth: `CONFIG_BT=m`, `CONFIG_BT_RFCOMM=m`, `CONFIG_BT_HCIBTUSB=m`
  (con `BT_BREDR=y`, `BT_LE=y`, `BT_RFCOMM_TTY=y`).
- Cámara: `CONFIG_MEDIA_SUPPORT=m`, `CONFIG_MEDIA_CAMERA_SUPPORT=y`,
  `CONFIG_MEDIA_USB_SUPPORT=y`, `CONFIG_USB_VIDEO_CLASS=m`.

`kernel/build.sh` comprueba en `check_mode` y `assert_config` que
`CONFIG_BT=m`, `CONFIG_BT_HCIBTUSB=m`, `CONFIG_MEDIA_SUPPORT=m` y
`CONFIG_USB_VIDEO_CLASS=m` estén presentes en la configuración final; el
artefacto CI contiene `btusb.ko.zst`, `bluetooth.ko.zst`, `uvcvideo.ko.zst`
y sus dependencias, y el invitado lista `KO_ZST_COUNT=210`.

Arranque limpio (sin petición de clase): ningún módulo `snd*`/`soundcore`,
`bridge`/`veth`/`nf_*`, `btusb`/`bluetooth`, `uvcvideo`, `cifs` ni `nfs`
está cargado. Lista real de `/proc/modules` al arrancar:
`virtio_net ahci usb_storage libahci ehci_pci ehci_hcd ata_piix xhci_pci
xhci_hcd usbcore usb_common r8169 libata` (`CLEAN_BOOT_MODULES_OK`).

## 2. ISO de servidor híbrida BIOS+UEFI y fail-fast kernel↔módulos

- `iso-builder/build-iso.sh` y `lib/boot-config.sh` aceptan `--cmdline-extra`
  (argumentos extra horneados en `isolinux.cfg` y `grub.cfg`, rechazando
  saltos de línea) y `--iso-name` (rechaza vacío, `/`, `..`, espacio en
  blanco o guion inicial).
- `scripts/sprint7/build-unified-iso.sh` reenvía ambos flags al constructor
  interno y añade `verify_kernel_modules`: lee la versión de `bzImage` desde
  el `config-*` del artefacto (`# Linux/x86 <ver> Kernel Configuration` +
  `CONFIG_LOCALVERSION`), la compara con `/lib/modules/<ver>`, exige que
  exista árbol de versión y módulos `.ko*`, y comprueba el `vermagic` de
  **todos** los `.ko.zst` (sin `grep -m1`/SIGPIPE bajo `pipefail`). Un
  desajuste aborta antes de empaquetar la ISO. El build final registró
  `verify-kernel-modules: OK (6.18.67-tinyalpine, 210 modules checked)`.
- Prueba negativa real: con un config falso `6.18.66` el constructor salió
  con rc=1 y `verify-kernel-modules: bzImage is '6.18.66-tinyalpine' but
  /lib/modules has '6.18.67-tinyalpine'`
  (`/home/usb/tmp/stage05/evidence/verify-mismatch.log`).
- Job CI `iso-server` (`needs: [kernel, rust]`) construye
  `tinyalpine-server-x86_64.iso` con `TINYALPINE_MODE=server`,
  `--iso-name tinyalpine-server-x86_64.iso` y
  `--cmdline-extra "tinyalpine.mode=server"`; ahora verifica con
  `kernel/lib/iso-check.sh` la estructura híbrida (ISO9660 + MBR + El Torito
  BIOS/EFI), el sidecar `.sha256`, `mode medium` y la presencia de
  `tinyalpine.mode=server` en la línea `cmdline` del manifiesto, y sube ISO,
  `.sha256` y manifiesto. Artefacto CI usado en el E2E:
  SHA-256 `a9955a80b80ee1818d61f26b98129610702b36a2a1a6a48b8315cc61d126dbb4`
  (36 700 160 bytes).
- Variante de persistencia construida localmente con el mismo kernel y
  binarios del run `50241186612`, añadiendo
  `--cmdline-extra "tinyalpine.mode=server tinyalpine.persist=UUID=8c8a92fd-f6c7-410a-897a-0161d2ef569d tinyalpine.exclude=cifs"`:
  SHA-256 `0eaf6c390953d8c28eaa524a8ea43c65f12f8ac03dfd54253381e70235074b2a`.
  (El E2E estándar usa la ISO del artefacto CI; la variante sólo cambia la
  cmdline horneada para probar persistencia y exclusiones sin `-append`
  externo.)

## 3. Edición Server y presupuesto <32 MB

`rc.init` en modo servidor (`tinyalpine.mode=server` en cmdline; sin flag de
arnés): `BOOT_MODE=server`, `WIFI_DISABLED: mode=server`,
`SOUND_DISABLED: mode=server`, red DHCP por `virtio-net`, SSH dropbear con
clave autorizada desde el share 9p read-only, consola en tty1 y serial. El
modo servidor no carga Wi-Fi, audio ni módulos de clase; el árbol
`/lib/modules/6.18.67-tinyalpine` queda enlazado (`MODULES_TREE_LINKED`).

Medición real en invitado de 256 MB (`-m 256`, QEMU+KVM `-enable-kvm -cpu
host -smp 2`, arranque directo desde ISO sin `-kernel`), con red y SSH ya
activos y antes de cualquier trabajo de módulos/tiny-apk:

| Arranque | `MemTotal` | `MemFree` | `Buffers+Cached+SReclaimable` | `used` derivado (`MemTotal-MemFree-Buffers-Cached-SReclaimable`) | `free` used |
|---|---:|---:|---:|---:|---:|
| BIOS (con `-device intel-hda -device hda-duplex`) | 232620 kB | 187000 kB | 15240 kB | **30416 kB (29.7 MiB)** | **30 MiB** (`free -m`) |
| UEFI (OVMF pflash) | 226468 kB | 182944 kB | 15192 kB | **28476 kB (27.8 MiB)** | **28476 kB** (`free -k`) |

Ambos por debajo de 32 MB (32 768 kB) con la fórmula derivada y con
`free -m`/`free -k`; el arnés exige ambos criterios <32 en el arranque BIOS y
el derivado <32768 kB en UEFI. Evidencia:
`evidence/e2e/bios-ssh.log` (`IDLE_USED_KB=30416`,
`IDLE_FREE_USED_MB=30`, `IDLE_RAM_OK`, `IDLE_RAM_FREE_OK`) y
`evidence/e2e/uefi-ssh.log` (`UEFI_IDLE_USED_KB=28476`,
`UEFI_IDLE_RAM_OK`).

## 4. Carga y descarga bajo demanda (real, vía `modprobe-ta`)

Rutas protegidas verificadas dentro del invitado: `/sbin/modprobe ->
modprobe-ta`, `/usr/lib/kmod/modprobe -> ../../sbin/modprobe-ta`,
`/sbin/modprobe-ta` ejecutable, `/etc/tinyalpine/module-exclusions.conf`
presente (`MODPROBE_WRAPPER_OK`, `KMOD_MODPROBE_WRAPPER_OK`,
`MODPROBE_TA_OK`, `EXCLUSIONS_CONF_OK`). `tinyalpine.exclude=` se persiste
en `module-exclusions.conf` en la etapa 2 de `rc.init`; el parser desactiva
la expansión de patrones (`set -f`) para que comodines como `snd*` queden
literales. En el arranque de persistencia con `tinyalpine.exclude=cifs` se
comprobó `CMDLINE_EXCLUDE_PERSISTED_OK`, `CMDLINE_EXCLUDE: cifs` en serie en
ambos arranques y `tiny-mod-trigger trigger cifs` rc=3 sin cargar `cifs`
(`EXCLUDED_CIFS_RC3_OK`).

Cada clase se cargó y descargó con `tiny-mod-trigger trigger <clase>` y
`--unload`, rc=0 en todos los casos y sin módulos residuales de la clase:

| Clase | Módulos cargados observados | Resultado |
|---|---|---|
| bluetooth | `btusb`, `btrtl`, `btintel`, `btbcm`, `bluetooth`, `ecdh_generic`, `ecc` | `LOAD_bluetooth_OK` / `UNLOAD_bluetooth_OK` |
| camera | `uvcvideo`, `videobuf2_vmalloc`, `videobuf2_memops`, `uvc`, `videobuf2_v4l2`, `videodev`, `videobuf2_common`, `mc` | `LOAD_camera_OK` / `UNLOAD_camera_OK` |
| audio (HDA virtual) | `snd_hda_intel`, `snd_intel_dspcfg`, `snd_hda_codec`, `snd_hda_core`, `snd_hwdep`, `snd_pcm`, `snd_timer`, `snd`, `soundcore` | `LOAD_audio_OK` / `UNLOAD_audio_OK` |
| cifs | familia `cifs` | `LOAD_cifs_OK` / `UNLOAD_cifs_OK` |
| nfs | familia `nfs` | `LOAD_nfs_OK` / `UNLOAD_nfs_OK` |
| docker | `bridge`, `veth`, `nf_nat`, `nf_conntrack`, `xt_conntrack`, `xt_MASQUERADE`, … | `LOAD_docker_OK` / `UNLOAD_docker_OK` |

Logs: `evidence/e2e/bios-ssh.log` (`MODULES_AFTER_LOAD_*`,
`MODULES_AFTER_UNLOAD_*`). No hubo hardware Bluetooth/UVC físico; la
evidencia es la carga/descarga real de los módulos del kernel CI en el
invitado y la ausencia en arranque limpio. La descarga en dos pasadas puede
emitir mensajes `FATAL: Module ... is in use` en la primera pasada de audio
y deja helpers benévolos (`grace`, `llc`, `nf_defrag_ipv4/6`), pero el
código de salida y las clases quedan limpias.

## 5. `tiny-apk` real por HTTPS y persistencia USB en frío

`tiny-apk update` dentro del invitado (HTTPS real contra
`dl-cdn.alpinelinux.org`) verificó firmas y descargó índices:
`v3.22-main`: 5647 paquetes, `firma: verificada`,
`v3.22.8-163-ge5808491252`; `v3.22-community-1`: 20741 paquetes,
`firma: verificada`, `v3.22.8-156-g8f1142f11b3` (`TINYAPK_UPDATE_OK`).
`tiny-apk info tzdata` respondió rc=0 (`TINYAPK_INFO_OK`).

Persistencia USB en frío, sin flag de guardado: imagen cruda de 62 MiB
(ext4 de 61 MiB con UUID `8c8a92fd-f6c7-410a-897a-0161d2ef569d`, etiqueta
`TAPERSIST`, entrada MBR tipo 0x83 en LBA 2048; SHA-256
`61b72b5dfe1abdeb2abafd123d37badb735dc722b4107e9a5f0d67e1f2e806e7`),
adjuntada como `usb-storage` tras `qemu-xhci`. La ISO variante lleva
`tinyalpine.persist=UUID=...` y `tinyalpine.exclude=cifs` en la cmdline.

- `init` resuelve `UUID=`/`LABEL=` con `/dev/disk/by-*` o escaneando
  superblocks ext2/3/4 antes de udev, rechaza valores vacíos/`..`/con `/`,
  reintenta hasta 15 s la enumeración asíncrona USB/virtio
  (`resolve_persist_device_wait`), monta ext4 en `/run/tinyalpine/persist`
  y coloca `upperdir`/`workdir` allí.
- `rc.init` omite el hook USB legado (`TAPERSIST` vfat) cuando
  `tinyalpine.persist=` está presente:
  `USB_PERSIST_HOOK_SKIPPED: tinyalpine.persist= (gestionado por init)` y
  sin `USB_PERSIST_COLD_FAIL`.
- Arranque 1 (`evidence/e2e/persist-boot1-*.log`): cmdline con UUID y
  exclusión, mount `/dev/sda1 on /run/tinyalpine/persist type ext4`, overlay
  con `upperdir=/run/tinyalpine/persist/upper`; escribe
  `/root/e2e-persist-proof.txt` y `direct-proof.txt` con el token
  `PERSIST-1797576564-284882`; ejecuta `tiny-apk update` y un `tiny-apk add
  tzdata` real por HTTPS contra un `--root` vacío en el ext4 persistente,
  generando `tzdata-2026f-r0.sqfs` (110592 bytes) y `world` con `tzdata`
  (`TINYAPK_ADD_OK`, `PERSIST_WORLD_OK`, `PERSIST_LAYER_OK`); apagado.
- Arranque 2 frío con la misma ISO e imagen: restaura ambos ficheros con
  el mismo token (`PERSIST_OVERLAY_COLD_OK`, `PERSIST_DIRECT_COLD_OK`) y
  conserva `world` y la capa `tzdata` en el disco
  (`PERSIST_WORLD_SURVIVED_OK`, `PERSIST_LAYER_SURVIVED_OK`).

Nota de honestidad sobre `tiny-apk add`: instalar en el `world` completo
del invitado falla por la protección intencional de rutas protegidas
(`kmod` incluye `sbin/modprobe`, guard de Etapas 3/4, no debilitado). Por
eso el `add` por HTTPS se prueba con un `--root` vacío sobre el ext4
persistente (symlink `/mnt/persist -> /run/tinyalpine/persist`, fuera de
`/run`), manteniendo intactos el staging en RAM y el guard de rutas.

## 6. Arnés E2E (`scripts/e2e-server-qemu.sh`) y resultados

El arnés (SPDX `GPL-3.0-or-later`) ejecuta un único QEMU a la vez bajo
`timeout`, sin `-kernel`/`-initrd` externos, exige que existan todos los
binarios de `CORE_DIR` para comparar hashes y aborta `wait_ssh` si QEMU
sale antes de tiempo:

1. Checks estáticos de la ISO: firma ISO9660 `CD001`, MBR `0x55AA`,
   `ta_iso_check_hybrid` (El Torito BIOS 0x00 + EFI 0xEF, validación y
   checksum) y sidecar `.sha256`.
2. BIOS con `-cdrom ISO -boot d -device intel-hda -device hda-duplex`,
   `-m 256`: SSH por `hostfwd`, RAM en reposo, hashes de binarios,
   exclusiones/envoltorios, módulos limpios, carga/descarga de las 6
   clases, `tiny-apk update`/`info`, marcadores serie y ausencia de pánico.
   Los SHA-256 de los seis binarios vistos en el invitado coinciden con los
   artefactos CI (`guest binary SHA-256 hashes match host CI artifacts`).
3. UEFI con OVMF pflash (`OVMF_CODE_4M.fd` read-only + copia escribible de
   `OVMF_VARS_4M.fd`), `-cdrom ISO -boot d`, `-m 256`: marcadores de modo
   servidor, RAM en reposo <32 MB, módulos limpios, SSH.
4. Persistencia USB en frío con dos ciclos de arranque/apagado, la ISO
   variante y la imagen ext4; incluye exclusión persistida de `cifs` y
   rechazo rc=3 de su carga.

Resultado final: **`E2E_SERVER_PASS=35`, `E2E_SERVER_FAIL=0`,
`E2E_SERVER_OK`** (`/home/usb/tmp/stage05/evidence/e2e/summary.txt` y
`e2e-run-final2.log`). SHA-256 registrados en `summary.txt`: ISO estándar
`a9955a80b80ee1818d61f26b98129610702b36a2a1a6a48b8315cc61d126dbb4`,
ISO variante `0eaf6c390953d8c28eaa524a8ea43c65f12f8ac03dfd54253381e70235074b2a`,
imagen `61b72b5dfe1abdeb2abafd123d37badb735dc722b4107e9a5f0d67e1f2e806e7`, UUID
`8c8a92fd-f6c7-410a-897a-0161d2ef569d`, token
`PERSIST-1797576564-284882`.

Pruebas de no regresión en host: `cargo test --target
x86_64-unknown-linux-gnu --bin init` → 20 passed (incluye rechazo de specs
`UUID=`/`LABEL=` vacíos o con traversal); `iso-builder/tests/run-tests.sh`
(22 + 11 checks, 0 fallos, 3 suites); `bash -n`/`sh -n` limpios en los
scripts tocados; `test-no-secrets.sh` limpio. No se modificaron el staging
en RAM, `LD_LIBRARY_PATH` de `tiny-apk run`, la protección de imágenes loop,
el subcomando `tui` ni el contrato de salida 0/1/2/3 de `tiny-persist`; sus
tests siguen pasando.

## 7. Limitaciones honestas

- No hay dongle Bluetooth ni webcam UVC emulados en QEMU: BT/UVC se
  certifican por presencia real de módulos en el kernel CI y carga/descarga
  real bajo demanda en el invitado, no por tráfico de hardware.
- El arranque UEFI se validó con OVMF 4M pflash sin Secure Boot.
- La ISO variante de persistencia se construyó localmente desde los
  artefactos CI del run `50241186612`; el job CI `iso-server` sólo
  construye y verifica la ISO estándar (el E2E QEMU se ejecuta en el host
  pequeño, no en Actions).
- `tiny-apk add` sobre el `world` del invitado queda bloqueado por el
  guard de `sbin/modprobe` (limitación conocida de Etapas 3/4); el flujo
  de instalación real por HTTPS se demuestra con `--root` dedicado.
- `verify_kernel_modules` deriva la versión esperada del `config-*` del
  artefacto (el `bzImage` comprimido no expone el banner en claro) y verifica
  los 210 módulos contra ella; no descomprime el `vmlinux` interno.
- El stderr de QEMU BIOS incluye avisos benignos de PipeWire del host
  (`pw.conf ... can't load config client.conf`); no son fallos del invitado.

## 8. Revisión

- Revisor independiente con `opunl/deepseek-v4.1-flash-free` sobre
  `7c0cc99`: **`APPROVED-WITH-NITS`**, sin bloqueantes
  (`docs/reports/REVIEW-feat-stage-05-server-release-e2e.md`).
- NITs aplicables cerrados en `32d4e50`: verificación de vermagic de todos
  los módulos y fallo sin árbol/módulos; asserts fuertes en CI `iso-server`;
  `set -f` en `tinyalpine.exclude=` más prueba E2E de persistencia/rechazo
  rc=3; guardas de `CORE_DIR` y `wait_ssh` en el arnés; validación estricta
  de `--iso-name`; rechazo de specs de persistencia vacías/traversal; ayuda
  y dependencias de verificación en `build-unified-iso.sh`.
- NITs no bloqueantes restantes (deuda menor): origen de versión del kernel
  vía `config-*` en vez de `bzImage`; ruido `FATAL ... is in use` en la
  primera pasada de descarga de audio y helpers residuales (`grace`, `llc`,
  `nf_defrag_ipv4/6`); aviso benigno de PipeWire del host en `bios-qemu.err`.
- Verificación final tras los NITs: run CI `50241186612` en verde y E2E
  QEMU+KVM 35/35 en verde sobre esos artefactos.
