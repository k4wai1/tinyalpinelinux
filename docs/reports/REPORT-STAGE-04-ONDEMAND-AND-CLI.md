<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-STAGE-04-ONDEMAND-AND-CLI

Módulos bajo demanda, exclusiones y CLI de `tiny-sys`/`tiny-persist`.

- Rama: `feat/stage-04-ondemand-modules-cli` (base `acb29c0`, Etapa 3.5).
- Binarios: `init`, `tiny-apk`, `tiny-net`, `tiny-persist`, `tiny-sys` y
  `tiny-mod-trigger` compilados para `x86_64-alpine-linux-musl` con
  `RUSTFLAGS='-C target-feature=+crt-static'`; verificados como ELF estáticos
  (`INTERP=0 NEEDED=0`).
- Validación final: QEMU+KVM `-m 512`, kernel 6.18.67 del CI (190 módulos),
  tarjeta Intel HDA virtual (`-device intel-hda -device hda-duplex`),
  `virtio-net`, disco ext4 en `/dev/vda` y USB FAT32 `TAPERSIST` para la
  prueba de arranque en frío.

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
  `plan <clase>`, `list`, y `load|unload <módulo|clase>` para la CLI de
  `tiny-sys`. Mapeo de programas (`aplay`, `mpv`, `pipewire`, `docker`,
  `bluetoothctl`, `mount.cifs`, `mount.nfs`…), sonda de hardware de audio por
  sysfs (PCI clase `0x0403`/modalias `bc04sc03` y USB interfaz `01`/`ic01`) y
  comprobación ELF de `libasound.so`, de modo que **cualquier** binario
  enlazado a ALSA dispara la clase `audio`, no sólo los nombres conocidos.
- Toda carga/descarga usa `modprobe-ta` (nunca `modprobe` directo). La descarga
  de una clase recorre toda su familia en orden de carga con dos pasadas y el
  código de salida refleja el estado final.
- `mod exclude <clase>` escribe patrones que cubren la familia completa
  (`snd*`/`soundcore`, `nf_*`/`xt_*`, etc.) e `include <clase>` los retira
  también de entradas antiguas no comodín.

## 2. Hook en `tiny-apk`

`add` dispara las clases de los paquetes instalados y `run` la clase del
programa **antes** de ejecutarlo (incluida la detección por `libasound.so`).
Es best effort (un módulo excluido o ausente no bloquea) y
`TINYAPK_NO_MOD_TRIGGER=1` lo desactiva. `run` sigue exponiendo las
bibliotecas del mountpoint fusionado mediante `LD_LIBRARY_PATH`
(`merged_library_path`), cubierto por pruebas unitarias.

Contratos heredados de la Etapa 3 re-verificados con la suite del host (242
pruebas, 0 fallos): rechazo de staging en RAM (`ensure_disk_staging`, incluido
el caso live/overlay cuyo `upperdir` es tmpfs), exposición de librerías del
mountpoint en `run` (`merged_library_path`) y protección de imágenes loop
compartidas (`loop_backing_mount`, `flock`/refcount).

## 3. CLI `tiny-sys` (sin TUI nueva)

- `status [--json]`: MemTotal/MemAvailable/Slab/AnonPages, VmRSS propio, zram
  real activo (`/proc/swaps` + `/sys/block/zram*`, sin asumir `zram0`), CPU,
  servicios runit y módulos bajo demanda cargados.
- Los servicios se enumeran desde el directorio de runit y se consultan con
  `sv status <dir>` por servicio (nunca `rc-service`); el JSON devuelve
  `{"name","state"}` reales.
- `mod list|load|unload|exclude|include <módulo_o_clase>`: exclusiones
  persistentes en `/etc/tinyalpine/module-exclusions.conf` (escritura atómica);
  `load|unload` delega en `tiny-mod-trigger` y propaga su código (3 = excluido).
- `zram resize <MB>`: redimensiona el zram activo; si está en uso como swap
  hace `swapoff`, escribe `disksize` y `swapon`.
- `shutdown|poweroff|reboot [--save]`: solo persiste con `--save`.
- Códigos estándar 0/1/2/3.

## 4. CLI `tiny-persist`

- `diff <destino>` (solo lectura, `+`/`-`/`~`), alias `rm`/`del`.
- `/etc/tinyalpine/persist.list` añade raíces validadas; las rutas mutables
  cubren credenciales Wi-Fi, llaves SSH, `module-exclusions.conf` y la
  caché/estado de tiny-apk.
- Seguridad: `save` no sigue symlinks (los guarda como enlaces) y `restore`
  usa `O_NOFOLLOW` padre a padre (`openat`) contra TOCTOU; `etc/ld.so.preload`
  se rechaza al parsear config/list, al añadir, en el manifiesto y al
  restaurar. Un manifiesto manipulado con `etc/ld.so.preload` y un symlink
  intermedio en la ruta de destino se rechazan (política, código 3, sin
  escribir a través del enlace).
- Códigos de salida 0/1/2/3: `0` OK, `1` error genérico/E-S, `2` uso o
  argumentos inválidos, `3` rechazo de política/seguridad (`etc/ld.so.preload`,
  symlink TOCTOU, traversal, dominio excluido o manifiesto manipulado).
  Los logs QEMU de la tabla 5 se capturaron antes de esta reclasificación
  (mostraban 1); el mapeo 0/1/2/3 está cubierto por el test unitario
  `exit_code_contract_is_0_1_2_3`.
- El subcomando `tui` (ratatui) preexistente de `acb29c0` se conserva
  **intacto** y documentado; NO se elimina porque se reutilizará en las
  Etapas 6–10. Las adiciones de la Etapa 4 son sólo CLI.
- Persistencia USB real en dos arranques: guardado con
  `tinyalpine.usb.persist=save`, apagado, y arranque nuevo sin flag que
  auto-restaura el token desde la partición `TAPERSIST`.

## 5. Resultados reales de QEMU+KVM (log serie)

Evidencia final: `stage04-serial-fixed6.log` y `cold-usb/evidence/*.log`.
El kernel y el árbol de módulos son el artefacto del CI; el initramfs del
arnés se reconstruyó con los módulos USB del mismo kernel para poder montar
`TAPERSIST` en el arranque en frío.

| Comprobación | Resultado real |
|---|---|
| Arranque limpio | `CLEAN_BOOT_ZERO_MODULES` (0 `snd*`, bridge/veth/nf_nat, btusb, uvcvideo, cifs, nfs) |
| Exclusiones duras | `btusb`: `EXCLUDED_TRIGGER_RC=3`, `EXCLUDED_LOAD_RC=3`, `EXCLUDED_SYS_LOAD_RC=3`, sin carga; audio: `EXCLUDED_AUDIO_TRIGGER_RC=3`, `EXCLUDED_AUDIO_LOAD_RC=3`, `EXCLUDED_AUDIO_ZERO_CHANGE`; `include` retira ambas (`INCLUDE_REMOVED`, `INCLUDE_AUDIO_REMOVED`) |
| Audio bajo demanda | `AUDIO_LOAD_RC=0` con `soundcore`, `snd`, `snd_pcm`, `snd_timer`, `snd_hda_intel`; `/proc/asound/cards` → `HDA-Intel - HDA Intel`; `APLAY_RC=0` y `card 0: Intel [HDA Intel]`; un binario genérico enlazado a `libasound.so` (`GENERIC_LIBSOUND_TRIGGER_RC=0`) carga `snd_hda_intel`; descarga limpia (`AUDIO_UNLOAD_RC=0`, todos `AUDIO_UNLOADED`) |
| Docker bajo demanda | `DOCKER_TRIGGER_RC=0`; `bridge`, `veth`, `nf_nat`, `xt_conntrack`, `xt_MASQUERADE` cargados y descargados (`DOCKER_UNLOADED`); `overlay` está compilado dentro del kernel (`CONFIG_OVERLAY_FS=y`) y por eso no aparece en `lsmod` |
| CIFS / NFS | `CIFS_LOADED rc=0` + `CIFS_UNLOADED`; `NFS_LOADED rc=0` + `NFS_UNLOADED` |
| Bluetooth / cámara | `BLUETOOTH_ABSENT_IN_BUNDLE`, `CAMERA_ABSENT_IN_BUNDLE` (el kernel no los compila; no hay dongle/webcam que emular) |
| `tiny-sys status` | Memoria/Slab/AnonPages/VmRSS reales, `zram1`, CPU y `sv status` con un servicio temporal (`SV_STATUS_OK`, `SV_STATUS_JSON_OK`) |
| Persistencia mismo arranque | `PERSIST_SAVE_RC=0`, `RESTORE_RC=0`, `RESTORE_PROOF_OK` |
| Seguridad de restauración | `LD_PRELOAD_RESTORE_RC=1` + `LD_PRELOAD_RESTORE_REJECTED`; `SYMLINK_RESTORE_RC=1` + `SYMLINK_NO_WRITE_THROUGH`; `LD_PRELOAD_ADD_RC=1` |
| Persistencia USB en frío | `USB_PERSIST_SAVE_OK` → apagado → arranque nuevo → `USB_PERSIST_COLD_RESTORE_OK`, mismo token (`USB_PERSIST_COLD_E2E_OK`) |

Hashes SHA-256 de los binarios vistos dentro del invitado:
`tiny-apk c6673487…4c1ecf`, `tiny-sys 1dded77f…684d0d`,
`tiny-persist 928d3341…199384`, `tiny-mod-trigger 99fc2522…7601c`.

Notas de honestidad:
- `MODULE_TREE: /lib/modules/6.18.67-tinyalpine/ (190 módulos)`.
- El kernel del CI es imprescindible: con el kernel viejo de la ISO del arnés
  los módulos del bundle no casan (`Exec format error`/símbolos desconocidos).
- `aplay -l` funciona en el arnés porque éste añade `libasound.so.2` y
  `/usr/share/alsa` a su capa; no son parte del rootfs base.
- `snd-usb-audio` está en el bundle y la sonda sysfs USB (`ic01`) tiene test
  unitario, pero el arnés solo emula la tarjeta PCI Intel HDA; no se probó
  hardware USB audio real.
- Bluetooth y UVC no existen en el kernel actual (`CONFIG_BT is not set`, sin
  `USB_VIDEO_CLASS`): las clases quedan implementadas y se reportan como
  ausentes del bundle.
- `tiny-sys` y `tiny-persist` conservan la TUI ratatui **preexistente** de la
  base `acb29c0` (subcomando `tui`), intacta a propósito: se reutilizará en
  las Etapas 6–10. Las adiciones de la Etapa 4 son sólo CLI. `tiny-persist`
  alinea ahora su contrato de salida al estándar 0/1/2/3 (ver sección 4).

## 6. Revisión

- DeepSeek API (`opunl/deepseek-v4.1-flash-free`): `APPROVED-WITH-NITS`; los
  NITs aplicables se corrigieron (`ba11486`), incluido el hook de `run` antes
  de ejecutar y el zram con `swapoff`/`swapon`.
- Verificación final de esta rama: pruebas unitarias del host y escenarios
  QEMU/KVM de la tabla 5 en verde.

## 7. Deuda conocida (no bloqueante)

- `pkg@edge` en `world` no lo interpreta el resolvedor (`@tag`).
- `zram resize` opera sobre el primer dispositivo zram activo.
- El árbol de módulos de la ISO de Sprint 8 no casa con su kernel visible;
  la validación usa el kernel+módulos del artefacto del CI.
