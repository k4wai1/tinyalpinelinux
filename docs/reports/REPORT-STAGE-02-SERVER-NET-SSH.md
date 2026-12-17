# REPORT-STAGE-02-SERVER-NET-SSH

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

- Rama: `feat/stage-02-server-net-ssh` (base: fin de Etapa 1, `ce3ed7f`)
- Fecha: 2026-12-17
- Licencia: GPL-3.0-or-later (el prompt pedía GPL-2.0-only, incompatible con
  la base GPL-3.0-or-later existente; se mantiene la del proyecto)

## Alcance

1. `tiny-net` CLI real: `detect`, `up`, `wifi scan|connect`, `status [--json]`
   con códigos 0/1/2/3 y sin TUI nueva.
2. Perfil Server mínimo (< 32 MB RAM en reposo), red real y SSH (dropbear).
3. Prueba real en QEMU + KVM (`-m 256M`), SSH desde el host y radio Wi-Fi
   simulada.

## `tiny-net` (`core-rs/src/net/` + `core-rs/src/bin/tiny-net.rs`)

- `detect`: escanea PCI/USB **y** las interfaces reales de `/sys/class/net`
  (las tarjetas virtuales como `mac80211_hwsim` o `virtio_net` no están en
  esos buses). Clasifica Ethernet vs Wi-Fi, resuelve el driver con
  `modules.alias`, respeta `module-exclusions.conf` (`WIFI_EXCLUDED`),
  informa `WIFI_DRIVER_PENDING`/`WIFI_FIRMWARE_MISSING` y `wifi: none (0 MB)`
  cuando no hay radio.
- `up [--iface]`: `ip link set up`, espera carrier, `udhcpc`; `--static
  addr/mask,gw,dns` tiene prioridad. Exit 3 sin interfaz, 2 ante uso
  incorrecto, 1 si un comando falla.
- `wifi scan|connect <ssid> [psk]`: `wpa_supplicant` con configuración
  escapada, rechazo de `\n`/`\r`/NUL (exit 2) y PSK enmascarada en la salida.
- `status [--json]`: tabla `IFACE ESTADO DRIVER IP GW DNS`; `--json` emite
  solo JSON en stdout (los ecos van a stderr).

## Perfil Server y SSH

- `assemble-guest-root.sh` con `TINYALPINE_MODE=server`: sin MangoWC, sin
  foot/htop/btop/mesa/ALSA ni eventos de escritorio; solo la base, `runit`,
  `dropbear`, `iw`, `wpa_supplicant`, `iproute2`, `eudev`, `kmod`.
- `rc.init` en modo server: `seatd` solo con escritorio; `bring_up_network`
  hace DHCP en la primera interfaz cableada, monta el share 9p de solo
  lectura e instala `authorized_keys` de root (la clave nunca va en el
  cmdline), y arranca `dropbear` con `sv up /run/service/dropbear`.
- Sin audio ni grafos en server (`WIFI_DISABLED`/`SOUND_DISABLED` salvo
  `desktop` o `tinyalpine.audio=1`).

## Prueba real en QEMU + KVM

Comando: kernel/initramfs extraídos de la ISO del CI, `-m 256
-enable-kvm -cpu host -netdev user,id=n0,hostfwd=tcp::2222-:22 -device
virtio-net-pci -virtfs ...hostshare`, arranque con `tinyalpine.mode=server`.

- **SSH real desde el host** (`ssh -p 2222 root@127.0.0.1`):
  `uname -a` → `Linux tinyalpine 6.18.67-tinyalpine ...`, autenticado por
  clave pública (`SSH_AUTHORIZED_KEYS_INSTALLED: 1 key(s)`).
- **TTY de control**: `ssh -tt ... 'tty'` → `/dev/pts/0` (pty asignada).
- **Red**: `eth0 UP 10.0.2.15/24`, gateway `10.0.2.2`, DNS `10.0.2.3`,
  `GW_PING_OK`, `NET_REACH_OK` (acceso real a dl-cdn.alpinelinux.org).
- **Wi-Fi simulado**: `mac80211_hwsim` crea `wlan0`/`wlan1`;
  `tiny-net detect` los lista como `wifi ... mac80211_hwsim`; con la
  exclusión activa → `WIFI_EXCLUDED mac80211_hwsim`.
- **RAM** con red + SSH + radio Wi-Fi activos: `free -m` → **32 MB usados**,
  suma de RSS de procesos ≈ 8 MB (udevd 2.8, dropbear 1.7, rc.init 1.6,
  sh 1.2, tee 0.5); el resto es kernel. Está en el límite de 32 MB.

## Límites / pendiente

- `modprobe mac80211_hwsim` falla con el `.ko.zst` del árbol (insmod directo
  sí funciona); el coldplug usa `modprobe`, así que la radio de prueba
  requiere `insmod` manual.
- El escritorio (MangoWC/foot) sigue en la edición desktop; server no lo
  incluye.
- Para bajar de 32 MB habría que recortar kernel (i915/virtio-gpu ya son
  módulos) o udevd.
