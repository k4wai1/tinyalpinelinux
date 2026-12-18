<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-STAGE-04-ONDEMAND-AND-CLI

Módulos bajo demanda, exclusiones y CLI de `tiny-sys`/`tiny-persist`.

- Rama: `feat/stage-04-ondemand-modules-cli` (base `acb29c0`, Etapa 3.5).
- Binarios: `init`, `tiny-apk`, `tiny-net`, `tiny-persist`, `tiny-sys` y
  `tiny-mod-trigger` compilados para `x86_64-alpine-linux-musl` con
  `RUSTFLAGS='-C target-feature=+crt-static'`; los seis verificados como ELF
  estáticos (`INTERP=0 NEEDED=0`).
- Validación: QEMU+KVM `-m 512`, kernel 6.18.67 del CI (190 módulos), tarjeta
  Intel HDA virtual (`-device intel-hda -device hda-duplex`), `virtio-net` y
  disco ext4 en `/dev/vda`.

## 1. Motor de activación bajo demanda (`core-rs/src/module/`)

- Catálogo de clases: `audio`, `docker`, `bluetooth`, `camera`, `cifs`, `nfs`
  con sus módulos núcleo en orden de dependencias.
- `plan()` comprueba **primero** las exclusiones (`module-exclusions.conf` y la
  blacklist de `modprobe.d`), después la presencia real en `lib/modules`
  (vía `modules.dep`, por eso encuentra rutas anidadas como
  `kernel/sound/core/snd.ko.zst`, y `modules.builtin`) y salta lo ya cargado.
  Un módulo excluido aborta con código 3; uno ausente del bundle se informa y
  nunca se finge una carga.
- `tiny-mod-trigger trigger <programa|clase> [--unload] [--dry-run]`,
  `plan <clase>`, `list`. Mapeo de programas (`aplay`, `mpv`, `pipewire`,
  `docker`, `bluetoothctl`, `mount.cifs`, `mount.nfs`…), sonda de hardware de
  audio por sysfs (PCI clase `0x0403` y USB interfaz `01`) y comprobación ELF de
  `libasound`.
- Toda carga/descarga usa `modprobe-ta` (nunca `modprobe` directo). La descarga
  de una clase recorre toda su familia en orden de carga con dos pasadas y el
  código de salida refleja el estado final.

## 2. Hook en `tiny-apk`

`add` dispara las clases de los paquetes instalados y `run` la clase del
programa **antes** de ejecutarlo. Es best effort (un módulo excluido o ausente
no bloquea) y `TINYAPK_NO_MOD_TRIGGER=1` lo desactiva.

## 3. CLI `tiny-sys` (sin TUI nueva)

- `status [--json]`: MemTotal/MemAvailable/Slab/AnonPages, VmRSS propio, zram
  real activo (`/proc/swaps` + `/sys/block/zram*`, sin asumir `zram0`), CPU,
  servicios `sv` y módulos bajo demanda cargados.
- `mod list|load|unload|exclude|include`: exclusiones persistentes en
  `/etc/tinyalpine/module-exclusions.conf` (escritura atómica); cargas vía
  `tiny-mod-trigger`.
- `zram resize <MB>`: redimensiona el zram activo; si está en uso como swap
  hace `swapoff`, escribe `disksize` y `swapon`.
- `shutdown|poweroff|reboot [--save]`: solo persiste con `--save`.
- Códigos estándar 0/1/2/3. Servicios con `sv`/runit, nunca `rc-service`.

## 4. CLI `tiny-persist`

- `diff <destino>` (solo lectura, `+`/`-`/`~`), alias `rm`/`del`.
- `/etc/tinyalpine/persist.list` añade raíces validadas (credenciales, llaves
  SSH, exclusiones, caché/estado de tiny-apk).
- Seguridad: `save` no sigue symlinks (los guarda como enlaces) y `restore`
  usa `O_NOFOLLOW` padre a padre (`openat`) contra TOCTOU; `etc/ld.so.preload`
  se rechaza al parsear config/list, al añadir, en el manifiesto y al
  restaurar.

## 5. Resultados reales de QEMU+KVM (log serie)

Evidencia del log serie del arnés (`harness.iso`, kernel del CI + módulos):

| Comprobación | Resultado real |
|---|---|
| Arranque limpio | `CLEAN_BOOT_ZERO_MODULES` (0 `snd*`, bridge/veth/nf_nat, btusb, uvcvideo, cifs, nfs) |
| Exclusiones duras | `tiny-sys mod exclude btusb` → `EXCLUDED_TRIGGER_RC=3`, `EXCLUDED_BTUSB_NOT_LOADED`; `EXCLUDE_PERSISTED`; `include` lo retira (`INCLUDE_REMOVED`) |
| Audio bajo demanda | `snd_hda_intel` cargado vía `modprobe-ta`; `/proc/asound/cards` → `HDA-Intel - HDA Intel`; descarga limpia con `AUDIO_UNLOAD_RC=0` (`AUDIO_UNLOADED` para `snd_hda_intel`, `snd_pcm`, `snd_timer`, `snd`, `soundcore`) |
| Docker bajo demanda | `bridge`, `veth`, `nf_nat`, `xt_conntrack`, `xt_MASQUERADE` cargados |
| CIFS / NFS | `CIFS_LOADED rc=0` + `CIFS_UNLOADED`; `NFS_LOADED rc=0` + `NFS_UNLOADED` |
| Bluetooth / cámara | `BLUETOOTH_ABSENT_IN_BUNDLE`, `CAMERA_ABSENT_IN_BUNDLE` (el kernel no los compila; no hay dongle/webcam que emular) |
| Persistencia | `PERSIST_SAVE_RC=0`, `RESTORE_RC=0` |
| Seguridad | `LD_PRELOAD_ADD_RC=1` (rechazado) |

Notas de honestidad:
- `MODULE_TREE: /lib/modules/6.18.67-tinyalpine/ (190 módulos)`.
- `aplay` del arnés no pudo ejecutarse (`libasound.so.2` no presente en el
  rootfs base); la tarjeta se verificó con `/proc/asound/cards`.
- El kernel del CI es imprescindible: con el kernel de la ISO de Sprint 8 los
  módulos del bundle no casan (`Exec format error`/símbolos desconocidos).

## 6. Revisión

- DeepSeek API (`opunl/deepseek-v4.1-flash-free`): `APPROVED-WITH-NITS`; los
  NITs aplicables se corrigieron (`ba11486`), incluido el hook de `run` antes
  de ejecutar y el zram con `swapoff`/`swapon`.

## 7. Deuda conocida (no bloqueante)

- `pkg@edge` en `world` no lo interpreta el resolvedor (`@tag`).
- Bluetooth y UVC no existen en el kernel actual (`CONFIG_BT is not set`, sin
  `USB_VIDEO_CLASS`): las clases quedan implementadas y se reportan como
  ausentes del bundle.
- `zram resize` opera sobre el primer dispositivo zram activo.
- El árbol de módulos de la ISO de Sprint 8 no casa con su kernel visible;
  la validación usa el kernel+módulos del artefacto del CI.
