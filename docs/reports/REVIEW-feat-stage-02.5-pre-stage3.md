# REVIEW feat/stage-02.5-pre-stage3

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

- Rama: `feat/stage-02.5-pre-stage3`
- Worktree: `/home/usb/tinyalpine-worktrees/feat-stage-02.5-pre-stage3`
- Rango: `14cc98f..80fc2c1` (2 commits: `99e15af`, `80fc2c1`)
- Fecha: 2026-12-17
- Alcance auditado: `git diff 14cc98f..HEAD` (5 ficheros)
- Reglas: solo lectura; no QEMU ni builds; sin commit/push.

## Veredicto final

**`APPROVED-WITH-NITS`**

Sin violación GPL, sin fallo de compilación musl (no se toca Rust), sin
panic/regresión de arranque y sin exceso grave de RAM. Hay dos defectos
reales de comportamiento (bypass de exclusiones y `wifi connect`) y varias
incoherencias del informe; no son bloqueantes según el protocolo, pero el
informe no debe darse por exacto tal como está.

## Licencia / build / arranque / RAM

- **SPDX OK:** los 5 ficheros del rango (
  `docs/reports/REPORT-STAGE-02.5-FIXES.md`,
  `iso-builder/rootfs-overlay/sbin/modprobe-ta`,
  `scripts/sprint4-boot/assemble-guest-root.sh`,
  `scripts/sprint4-boot/rc.init`,
  `scripts/sprint7/build-unified-iso.sh`) llevan
  `GPL-3.0-or-later`. Sin dependencias nuevas ni licencias incompatibles.
- **Arranque:** el log real `/home/usb/tmp/stage025/qemu/serial.log`
  muestra arranque server completo, DHCP, SSH, `BOOT_TEXT_OK` y
  `WIFI_DISABLED: mode=server`. `udevd` solo bajo `tinyalpine.desktop=1`
  (`rc.init:139`) es coherente con el gating de la sesión desktop
  (`rc.init:724`) y no rompe el perfil server (devtmpfs + coldplug);
  tampoco deja sin udevd al desktop, que ya exige el mismo flag.
- **RAM:** `free -m` del log guardado da `used=31` MB (`total=227`) en
  server+SSH; no hay evidencia guardada del escenario b) ni de las cifras
  de `Slab`/`AnonPages` (ver NIT 3).

## Hallazgos

### NIT 1 (REAL) — `modprobe-ta` no cubre todas las rutas: la exclusión se salta

El wrapper comprueba el nombre literal de los argumentos y luego delega en
kmod (`modprobe-ta:31-46`), pero deja rutas directas a kmod/BusyBox sin
filtro:

- `/usr/lib/kmod/modprobe` es un symlink público creado en
  `assemble-guest-root.sh:193-195` y usado como destino de
  `modprobe-ta:45-46`. Invocar `/usr/lib/kmod/modprobe mac80211_hwsim`
  ejecuta kmod directamente y **no** pasa por `modprobe-ta`.
- `/bin/kmod modprobe mac80211_hwsim` idem (`/bin/kmod` existe en el root;
  además `modprobe-ta:48` cae a `/bin/busybox modprobe` si falta el
  symlink).
- `/bin/modprobe` es applet de BusyBox: `assemble-guest-root.sh:205-207`
  enlaza *todos* los applets de `busybox --list`; en el root real existe
  `/bin/modprobe -> busybox` (visto en
  `/home/usb/tmp/stage02/patch/squashfs-root/bin/modprobe`). Por PATH
  normal gana `/sbin/modprobe` (`rc.init:13`), pero una llamada explícita
  `/bin/modprobe` o un PATH con `/bin` antes que `/sbin` salta exclusiones.
- Si `/sbin/modprobe` no fuese symlink, `assemble-guest-root.sh:196-197`
  lo deja como `/sbin/modprobe.upstream` ejecutable (otra vía directa).
- `modprobe-ta` solo compara el argumento literal contra las exclusiones:
  `modprobe <alias/modalias>` que kmod resuelve a un módulo excluido no se
  detecta (p. ej. un alias de `modules.alias` que resuelve a
  `mac80211_hwsim`).

Arreglo concreto sugerido: renombrar el binario real de kmod a una ruta no
enlazable por usuarios (p. ej. `/usr/libexec/kmod/kmod`), hacer que
`/bin/kmod`, `/usr/lib/kmod/modprobe`, `/usr/lib/kmod/modinfo` sean
wrappers que apliquen la lista de exclusiones (incluyendo resolución de
alias o generando reglas `install <mod> /bin/false` en
`/etc/modprobe.d/` desde `module-exclusions.conf`, expandiendo prefijos
`*` sobre el árbol de módulos) y luego `exec` el binario real con el
`argv[0]` correcto; apuntar `/bin/modprobe` a `/sbin/modprobe` (o
eliminar ese applet de BusyBox) y borrar/no dejar ejecutable
`modprobe.upstream`. Añadir prueba que invoque todas las rutas.

### NIT 2 (REAL) — `wifi connect`: DHCP antes de asociar y `rc=0` al expirar

- `connect_argv` (`core-rs/src/bin/tiny-net.rs:270-291`) sigue incluyendo
  `udhcpc` en la posición 4 (`:289`), y `cmd_connect` ejecuta todo el plan
  (`:654`) *antes* de llamar a `wait_for_association` (`:657`). Esto
  contradice el informe (`REPORT-STAGE-02.5-FIXES.md:55-56`, "espera
  asociación ... antes de `udhcpc`"); la NIT 1 de la etapa 2 sigue abierta.
- Si la asociación no llega en `ASSOC_TIMEOUT` (15 s, `:50`), `:657-662`
  solo imprime un `aviso` y devuelve `Ok(())`; `dispatch` sale con
  **código 0**. El requisito de devolver `rc != 0` claro no se cumple.
- `wait_for_association` (`:414-440`) no pone timeout al proceso hijo
  (`Command::output()` en `:422` y `:428`): si `wpa_cli`/`iw` se cuelgan,
  el bucle puede exceder indefinidamente el timeout de 15 s (solo se
  comprueba entre comandos).

Arreglo concreto: separar el plan en `ip up` + `iw power_save off` +
`wpa_supplicant -B`, esperar asociación con deadline real (matar/limitar
hijo o usar timeout), y solo después ejecutar `udhcpc`; si expira,
devolver `Err(NetError::new(...))` (código 1) en lugar de aviso.
Aplicarlo también al camino TUI (`:884`) y añadir test de orden y de
código de salida.

### NIT 3 — Cifras de RAM del informe inconsistentes/no soportadas por log

`REPORT-STAGE-02.5-FIXES.md:44-47` afirma para a) `used 31 MB` y a la vez
`MemAvailable 132552 kB` (~129 MiB). Con `-m 256M` (total observado
227 MiB), `available` de 187 MiB y `used` de 31 MB son compatibles
(`/home/usb/tmp/stage025/qemu/serial.log`: `Mem: 227 31 183 2 13 187`),
pero `132552 kB` no cuadra con `used=31 MB` (implicaría ~95 MiB usados) ni
con el único log local. Tampoco hay log guardado de `Slab 15984 kB`,
`AnonPages 916 kB` ni del escenario b) (`128276 kB`). Alinear la tabla con
la salida cruda real y guardar la evidencia; si las cifras son de otra
corrida, documentarla.

### NIT 4 — El split de firmware con `--root-dir` no extrae firmware de `root.sqfs`

`REPORT-STAGE-02.5-FIXES.md:59-60` dice que se aplica también con
`--root-dir`. En `build-unified-iso.sh:230-253`, con `ROOT_DIR` se crea
`firmware.sqfs` (`:235-236`), pero la eliminación de `lib/firmware` solo
ocurre si `ROOT_SRC_DIR = $W/guest-root` (`:242-243`); después `:249-251`
hace `mksquashfs "$ROOT_SRC_DIR"` sobre el árbol completo de `--root-dir`,
de modo que el firmware queda **duplicado** en `root.sqfs` y
`firmware.sqfs`. Arreglo: para `--root-dir`, construir `root.sqfs` desde
una copia temporal sin `lib/firmware` (o usar exclusión de `mksquashfs`),
sin mutar el árbol del usuario; o mover y restaurar con `trap`. Si no se
quiere tocar, corregir el informe y el comentario (`:228-229`).

### NIT 5 — `dropbearkey` solo se verifica en perfil server

`assemble-guest-root.sh:94-99` añade `/usr/bin/dropbearkey` a
`REQUIRED_BINS` solo en la rama `server`; la rama desktop (`:99-103`) no
lo incluye, aunque `rc.init:159-161` lo usa en ambos perfiles. El informe
(`:57-58`) lo enuncia sin matizar. Añadirlo también a la lista desktop.

### NIT 6 — Mensaje de commit impreciso

`99e15af` atribuye a ese commit "tiny-net detect: virtual links ... no
longer labelled Ethernet", pero `tiny-net.rs` no está en
`git diff 14cc98f..HEAD --name-only` (ya venía corregido en la base,
`e8ea41a`/`14cc98f`). No afecta al árbol, pero confunde la trazabilidad.

## Resumen de verificación por requisito

1. Symlinks `/usr/lib/kmod/modprobe -> /bin/kmod` y delegación: existen
   (`assemble-guest-root.sh:193-195`, `modprobe-ta:45-46`), pero hay
   bypass real por `/usr/lib/kmod/modprobe`, `/bin/kmod`, `/bin/modprobe`
   (BusyBox), `.upstream` y alias -> **NIT 1**.
2. `wifi connect`: timeout 15 s en código, pero `rc=0` al expirar, DHCP
   sigue antes de asociación y sin timeout por comando -> **NIT 2**.
3. Licencia: **OK** en los 5 ficheros del rango, sin dependencias nuevas.
4. Coherencia del informe: **NO** en NITs 2 (orden asociación/DHCP), 3
   (RAM), 4 (`--root-dir`) y 5 (`dropbearkey`).
