<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — rama `feat/stage-02-server-net-ssh`

- Base: `ce3ed7f` (fin Etapa 1)
- Cabeza auditada: `75b2b38` (merge de `936fc65`, `e2fad3d`, `f03cb5e`)
- Worktree: `/home/usb/tinyalpine-worktrees/feat-stage-02-server-net-ssh`
- Fecha: 2026-12-16
- Revisor: subagente reviewer (solo lectura; sin QEMU ni builds pesados)
- **Veredicto inicial: `BLOCKED`** (superado; ver "Re-revisión e8ea41a" al final: `APPROVED-WITH-NITS`)

## Resumen ejecutivo

La rama aporta un módulo `core-rs/src/net/` con parsers reales y tests
razonables, amplía `tiny-net` con `detect`/`up`/`wifi`/`status --json` y añade
dropbear + `bring_up_network` + perfil server en `rc.init`. Sin embargo hay
fallos funcionales verificables que incumplen el objetivo de la etapa:

1. El servicio runit de dropbear **nunca se arranca** en el arranque real
   (`[ -S .../supervise/control ]` es falso porque runit crea un FIFO, no un
   socket). `SSHD_STARTED` no se emite y dropbear permanece `down`.
2. `tiny-net status --json` **no emite JSON válido**: `capture()` imprime los
   comandos `$ ip ...`/`$ iw ...` por stdout antes del array JSON.
3. Los códigos de salida 0/1/2/3 **no son coherentes**: `ip`, `iw`,
   `wpa_supplicant` y `wpa_cli` pueden fallar y `tiny-net` devuelve 0.
   `--static` se ignora si `udhcpc` existe.
4. `assemble-guest-root.sh` sigue haciendo **obligatorio** el stack gráfico
   (MangoWC fail-closed) y de audio (foot, alsa, mesa, etc.) también para una
   edición server, contra el objetivo "sin bloatware gráfico/audio en server".

No hay stubs/mocks donde debía haber implementación (dropbear y busybox son
paquetes reales; los parsers no son triviales), pero las afirmaciones de los
mensajes de commit ("started after the network is up", "Standard exit codes
0/1/2/3") no se corresponden con el código. La prueba QEMU+KVM de la etapa no
está documentada ni presente en la rama: queda **pendiente** y no se afirma
haberla ejecutado.

---

## BLOCKERS

### B1 — El servicio dropbear nunca se arranca (test `-S` sobre un FIFO)

`scripts/sprint4-boot/rc.init:220-221`:

```sh
if [ -S /run/service/dropbear/supervise/control ]; then
    sv up dropbear >/dev/null 2>&1 && echo "SSHD_STARTED"
fi
```

runit crea `supervise/control` como **FIFO** (named pipe), no como socket Unix.
Verificado en el binario `runsv` real del guest-root de la etapa anterior
(`/home/usb/tmp/sprint8/scratch/guest-root/usr/sbin/runsv`: importa `mkfifo` y
contiene el literal `"log/supervise/control exists but is not a fifo"`). Por
tanto `[ -S ... ]` es siempre falso, `sv up dropbear` no se ejecuta, y como
`setup_services` crea `/run/service/dropbear/down` (`rc.init:158`), dropbear se
queda permanentemente abajo. El commit `936fc65` afirma "started after the
network is up"; no es cierto.

Arreglo: usar `[ -p /run/service/dropbear/supervise/control ]` (o `[ -e ... ]`)
o, mejor, llamar directamente `sv up dropbear` comprobando `command -v sv` y
dejar que `sv` espere/valide, sin depender del tipo del nodo de control.

### B2 — `status --json` contamina la salida con ecos de comandos

`core-rs/src/bin/tiny-net.rs:342-345` (`capture` hace `println!("$ {}", ...)`),
llamado desde `cmd_status` en `:613-615` y `:634`.

Con una interfaz real, `tiny-net status --json` imprime:

```
$ ip -br addr
$ ip route
$ iw dev wlan0 link
[{"iface":...}]
```

El JSON resultante no es parseable por `jq`/consumidores. El modo `--dry-run`
además mete filas falsas (`"$"`) en `parse_ip_brief`. Arreglo: `capture` no
debe escribir nada a stdout (o `cmd_status --json` debe silenciar el eco).

### B3 — Códigos de salida 0/1/2/3 incoherentes y `--static` ignorado

- `run_argv` devuelve el código del proceso (`tiny-net.rs:327-340`), pero en
  `cmd_up` (`:480`, `:495`), `cmd_connect` (`:574-576`) y `cmd_disconnect`
  (`:664`) el `i32` se descarta con `?`/`map(|_| ())`. Si `ip link set ... up`,
  `ip addr add`, `iw ... power_save off`, `wpa_supplicant` o `wpa_cli` fallan,
  `tiny-net` sale con 0, contradiciendo la cabecera `:14-15` y `--help`.
- `cmd_up` (`:486-506`): si `udhcpc` está instalado, `--static` se ignora por
  completo (solo se usa en el `else` cuando falta `udhcpc`). El commit afirma
  "static fallback", pero el usuario que pide IP estática en el guest normal
  (que sí trae `udhcpc` de busybox) obtiene DHCP.
- `command_available("udhcpc")` puede ser falso pero `ip`/`iw` también pueden
  faltar; `capture` los reporta como código 1 en vez de 3 ("no disponible").

Arreglo: propagar el código de salida de cada comando (`if code != 0 {
return Err(NetError::new(...)) }`), preferir `--static` cuando se pasa, y
mapear "herramienta ausente" a 3 de forma consistente.

### B4 — `assemble-guest-root.sh` mantiene bloatware gráfico/audio obligatorio en server

`scripts/sprint4-boot/assemble-guest-root.sh:42-49` instala siempre
`alsa-utils alsa-ucm-conf sof-firmware foot ... seatd xkeyboard-config
fontconfig ttf-dejavu` y `wlroots0.20 scenefx pango cairo mesa*`; `:127-136`
hace fail-closed si falta `mango`, y `:75-78` exige `foot`/`aplay`/`amixer`.
No existe perfil server ni variante de paquetes: la "Edición Server" no puede
construirse sin el stack gráfico/audio. Aunque en runtime no se arranque, el
criterio de la etapa ("sin bloatware gráfico obligatorio en server") no se
cumple en el ensamblado. Arreglo: gatear el bloque gráfico/audio/MangoWC por
perfil (p. ej. `TINYALPINE_PROFILE=server|desktop`) y dejar un conjunto server
mínimo (`busybox-static musl kmod dropbear runit iproute2 iw wpa_supplicant
wireless-regdb ca-certificates curl`).

### B5 — "SSH funcional": dropbear no tendría forma de autenticar aunque arrancara

Aunque se corrija B1, no se provisiona ninguna credencial: no se fija
contraseña de root ni se instala `/root/.ssh/authorized_keys` (grep en
`scripts/`, `iso-builder/`, `core-rs/src/` no encuentra `chpasswd`,
`authorized_keys` ni `passwd root`). En `alpine-baselayout` la cuenta root de
`/etc/shadow` viene bloqueada por defecto. El commit y el objetivo hablan de
"SSH funcional", pero solo se inicia un daemon que rechazará todo login. Si el
alcance pretendido era únicamente "daemon escuchando", debe documentarse
explícitamente y no llamarse funcional; si no, falta un mecanismo de
provisión de clave/contraseña (p. ej. cmdline `tinyalpine.ssh.key=...` o
autorizar la clave inyectada por overlay).

---

## NITs (numeradas, no bloqueantes por sí solas)

1. **Wi-Fi connect: DHCP antes de la asociación** —
   `tiny-net.rs:257-278` (`connect_argv` ejecuta `udhcpc` justo tras
   `wpa_supplicant -B`) y `:574-577` espera la asociación al final. El DHCP
   suele fallar antes de que `wpa_cli status` dé `COMPLETED`. Mismo orden en
   `rc.init:213-216`. Debería esperarse asociación antes de `udhcpc`.
2. **La TUI de `tiny-net` salta `validate_value`** — `connect_captured`
   (`tiny-net.rs:789-809`) escribe `wpa_config(ssid, password)` sin rechazar
   `\n`, `\r` ni NUL; solo la CLI los valida (`:559-563`). Un SSID pegado en
   la TUI podría inyectar directivas. Unificar la validación en
   `wpa_config`/`connect_captured`.
3. **Permisos del fichero WPA** — `tiny-net.rs:570-572` crea
   `/run/tiny-net/<if>.conf` con los permisos por defecto (normalmente 0644),
   exponiendo la PSK a otros procesos/usuarios. Usar `0600` (o directorio
   `0700`).
4. **`modalias_field` puede dar falso positivo con "bc"** —
   `detect.rs:74-89` busca la subcadena `bc` en cualquier byte del modalias;
   como `b`/`c` son hexadecimales puede encontrarla dentro de un vendor/device
   ID (p. ej. `v000010ECd0000BC01...`) y leer dos dígitos equivocados como
   clase PCI. Debe exigir un límite de campo (`v...d...sv...sd...bcXX`).
5. **Clasificación USB imprecisa** — `detect.rs:111-119` trata `ic=02`
   (USB CDC communications) como Wi-Fi, lo que clasifica Ethernet USB CDC como
   Wi-Fi; además tarjetas USB Ethernet con `ic=FF` (r8152/ax88179) no se
   detectan si el driver no empieza por `eth`/`en` (`classify_device` solo
   mira nombre de interfaz `wlan/wl`, `:131-139`). Los tests actuales no
   cubren estos casos.
6. **Exclusiones divergentes entre `tiny-net` y coldplug** — `cmd_detect`
   (`tiny-net.rs:427`) solo lee `module-exclusions.conf`, mientras
   `coldplug.rs:187-190` lee también
   `/etc/modprobe.d/tinyalpine-blacklist.conf`. Afortunadamente
   `/sbin/modprobe` es el wrapper `modprobe-ta` que aplica ambos, pero
   `detect` puede anunciar `$ modprobe <drv>` de un módulo que el wrapper
   rechazará. Reutilizar `coldplug::load_exclusions` o leer ambos ficheros.
7. **Wi-Fi no arranca en modo server** — `rc.init:551-558` desactiva
   `wifi_setup` con `boot_mode=server` y `coldplug.rs:55-57` (`Profile::server`
   `wifi:false`) excluye los drivers Wi-Fi. `bring_up_network` solo actúa sobre
   interfaces `wlan*` ya existentes, así que con una tarjeta Wi-Fi y
   `/etc/wpa_supplicant.conf` en modo server no hay carga de driver ni
   autodetección Wi-Fi en el boot. Si la "autodetección Wi-Fi" de la etapa debe
   funcionar en server, falta cargar el módulo (respetando exclusiones) antes
   de `wpa_supplicant`; si se mantiene el gate por RAM, documentarlo.
8. **`wpa_supplicant` solo mira `/etc/wpa_supplicant.conf`** —
   `rc.init:209-210` no lee el config que genera `tiny-net` en
   `/run/tiny-net/<if>.conf` (`tiny-net.rs:46,564`), por lo que una conexión
   hecha con `tiny-net wifi connect` no sobrevive ni se reutiliza en boot
   salvo persistencia manual.
9. **`mac80211_hwsim=m` en el fragment de producción** —
   `kernel/configs/tinyalpine.config:182`. Es aceptable como `=m` porque no se
   carga sin `modprobe` (no tiene modalias que lo autoloaden) y solo añade
   unos KB al `all-modules.sqfs`; aun así es un módulo de test en el kernel de
   producción. Recomendación: moverlo a un fragmento de test (o incluirlo en
   `module-exclusions.conf` por defecto) y documentar el coste.
10. **`dropbearkey` no se verifica en ensamblado** —
    `assemble-guest-root.sh:78` comprueba `/usr/sbin/dropbear` pero no
    `/usr/sbin/dropbearkey`; el `run` de dropbear (`rc.init:153-156`) redirige
    a `/dev/null` los errores de generación de claves. Si faltara
    `dropbearkey`, dropbear fallaría sin diagnóstico. Añadir la ruta al bucle
    fail-closed y comprobar el estado de generación.
11. **Tests duplicados y sin cubrir los caminos rotos** — los parsers de
    `iw scan` y `wpa_config` están duplicados en `tiny-net.rs` y `net/*.rs`;
    no hay test de `--json` limpio, de propagación de exit codes, de la TUI
    `connect_captured` ni de `modalias_field` con "bc" en el ID. Los tests
    existentes (8 en `detect.rs`, 5 en `wpa.rs`, 5 en `status.rs`, ~10 en
    `tiny-net.rs`) son reales y no triviales, pero no habrían detectado B2/B3.
12. **`bring_up_network` bloquea el arranque hasta ~37 s sin red** —
    `rc.init:199-206`: 15×0.5 s de carrier + `udhcpc -t 10 -T 3` (30 s) por
    interfaz antes de arrancar dropbear y antes de mostrar la consola. En un
    server sin cable retrasa mucho el prompt; conviene bajar timeouts o
    lanzarlo en segundo plano.
13. **`run_console` / perfil** — el bloque desktop (`rc.init:679-680`) solo
    excluye `nomodeset|mode=console`, no `mode=server`; con
    `tinyalpine.mode=server tinyalpine.desktop=1` se arranca MangoWC. Menor,
    pero conviene que server tenga prioridad.
14. **Falta informe de etapa** — no se añadió `REPORT-STAGE-02-*.md`; el
    único registro son los mensajes de commit. Documentar alcance, tests y
    pendientes (QEMU+KVM) evitaría las afirmaciones excesivas de los commits.

---

## Auditoría punto por punto (según el encargo)

1. **`core-rs/src/net/` y `tiny-net.rs`**
   - Subcomandos `detect`, `up`, `wifi scan/connect`, `status --json`,
     `disconnect`, `tui` y aliases: presentes. `--json` roto por B2.
   - Clasificación PCI (`bc02sc00` Ethernet / `bc02sc80` Wi-Fi) y USB:
     implementada con tests, pero con los defectos de NIT 4/5.
   - Exclusiones exactas, prefijo `*`, `blacklist`, comentarios: implementadas
     y probadas en `detect.rs:203-225,473-482`; divergencia con blacklist de
     modprobe.d en NIT 6.
   - Wi-Fi 0 MB sin hardware/excluido: `cmd_detect` imprime
     `wifi: none (0 MB)` sin hardware (`:422-425`) y `WIFI_EXCLUDED` sin
     `modprobe` si está excluido (`:442-445`); el "0 MB" es un literal, no una
     medición, pero el diseño no carga módulos en esos casos.
   - SSID/PSK: `validate_value` rechaza `\n`, `\r`, NUL y `escape_wpa` escapa
     `\` y `"` (`wpa.rs:15-29,177-194`); PSK no aparece en argv ni logs y
     `mask_psk` la oculta (`wpa.rs:47-80`, `tiny-net.rs:566-569`). La TUI
     evade la validación (NIT 2) y el fichero queda 0644 (NIT 3).
   - Códigos 0/1/2/3: parseo CLI y errores de uso (2) y no-encontrado (3) bien
     definidos en tests; fallos de comandos del sistema devuelven 0 (B3).
   - Tests: reales y variados (modalias PCI/USB, alias patterns, firmware,
     iw scan, wpa status/link, ip brief, route, resolv, JSON escape, argv,
     validación) pero con huecos (NIT 11).
2. **`scripts/sprint4-boot/rc.init`**
   - `bring_up_network`: DHCP Ethernet con espera de carrier; wpa_supplicant
     solo con config (pero sin esperar asociación, NIT 1, y sin leer config de
     tiny-net, NIT 8); `sv up dropbear` inalcanzable por B1.
   - dropbear como servicio runit con generación de claves de host ed25519 +
     RSA 2048: script correcto en sí, pero B1 impide arrancarlo y B5 impide
     autenticar; `dropbearkey` no verificado (NIT 10).
   - seatd solo con `tinyalpine.desktop=1` (`:143-147`): correcto.
   - Modo server sin autopruebas: `interactive=1` con `mode=server`
     (`:46`) salta el bloque largo (`:263-387`); sin poweroff: cae en
     `run_console` (`:812-813`), loop que nunca sale. Correcto salvo NIT 13.
3. **`assemble-guest-root.sh`**
   - dropbear real: `apk add ... dropbear` (`:41`) y verificación de
     `/usr/sbin/dropbear` (`:78`): correcto (no stub); falta `dropbearkey`
     (NIT 10).
   - Bloatware gráfico/audio obligatorio en server: B4.
4. **`kernel/configs/tinyalpine.config`**
   - `CONFIG_MAC80211_HWSIM=m` (`:182`) con `CFG80211=m`/`MAC80211=m`
     presentes (`:143-144`). Aceptable en producción solo porque es `=m` y no
     autoloadable; idealmente fragmento de test (NIT 9). No hay script en la
     rama que lo cargue para el escenario QEMU.
5. **Licencia / musl / RAM**
   - SPDX `GPL-3.0-or-later` presente en todos los ficheros nuevos/tocados
     (`net/*.rs`, `tiny-net.rs`, `rc.init`, `assemble-guest-root.sh`,
     `kernel/configs/tinyalpine.config:1`, `Cargo.toml` ya lo tenía). Sin
     dependencias nuevas (solo std + ratatui/crossterm preexistentes).
     `tiny-net` escribe `\n` con `std::fs`, sin libc externa; musl se mantiene
     (no se verificó compilación en esta revisión; CI/compilación pendiente).
   - < 32 MB en reposo (razonamiento, **no medido**): en `mode=server` se
     arrancan kernel+initramfs, `runsvdir` + `runsv` de udevd/dropbear (down
     por B1), `udevd`, dropbear (si B1 se corrige), busybox/PID1 y la shell de
     consola; `coldplug` de server solo carga storage/HID/Ethernet;
     `wifi_setup`/`sound_setup` están desactivados (`:551-563`);
     `seatd` no se registra; dockerd está `down` salvo extensión Docker (no
     presente en root base); MangoWC/foot no se lanzan. Con el bloque largo de
     autopruebas omitido, el RSS esperado (kernel+slab+udevd+dropbear+busybox)
     está en el orden de 20–30 MB, por lo que el diseño **puede** cumplir
     < 32 MB, pero falta la medición QEMU+KVM de la etapa. (Nota: `root.sqfs`
     sí contiene el stack gráfico/audio; su peso no es RSS salvo page cache
     reclamable, pero B4 sigue incumpliendo el ensamblado server.)
6. **Honestidad**
   - Se afirma SSH arrancado (falso por B1), códigos 0/1/2/3 estándar (falso
     por B3) y fallback estático (parcial por B3). No hay evidencia QEMU de la
     etapa en la rama; la prueba QEMU+KVM queda **pendiente** y así debe
     registrarse antes de declarar cumplido el objetivo de < 32 MB y SSH real.

---

## Validación realizada por el revisor

- `git log --oneline ce3ed7f..HEAD` y `git diff --stat ce3ed7f..HEAD`; lectura
  completa de `core-rs/src/net/*.rs`, `core-rs/src/bin/tiny-net.rs`,
  `scripts/sprint4-boot/rc.init`, `assemble-guest-root.sh`,
  `scripts/sprint7/build-unified-iso.sh`, `core-rs/src/coldplug.rs`,
  `core-rs/src/bin/init.rs` y fragmento de kernel.
- `bash -n` de `rc.init` y `assemble-guest-root.sh` (sintaxis OK).
- Verificación estática del tipo de `supervise/control` de runit inspeccionando
  el binario `runsv` real del guest-root (importa `mkfifo` y contiene el
  chequeo `"exists but is not a fifo"`).
- Comprobación de rutas de dropbear/dropbearkey y del contenido de
  `/etc/passwd`/`/etc/shadow` del guest-root de etapas previas (root sin
  mecanismo de login provisionado).
- No se ejecutó QEMU ni compilación Rust/cargo (restricción de revisión y
  host limitado); la compilación musl y la medición de RAM/SSH real quedan
  pendientes para la validación del orquestador.

---

## Re-revisión e8ea41a

- Fecha: 2026-12-17
- Cabeza: `e8ea41a` (base `ce3ed7f`)
- Revisor: subagente reviewer (solo lectura; sin QEMU ni builds)
- **Veredicto final: `APPROVED-WITH-NITS`**

Nota de estado del árbol: además de `REVIEW-...md` (untracked), el worktree
tiene `scripts/sprint4-boot/rc.init` **modificado sin commitear** (solo la
función `provision_ssh_keys`, ver punto 5). El análisis evalúa HEAD y señala
la diferencia donde importa.

### Puntos del BLOCKED anterior

1. **`sv up dropbear` — CERRADO.** `scripts/sprint4-boot/rc.init:248-262`
   espera a que exista el directorio `/run/service/dropbear/supervise`
   (`:250-253`) y llama `sv up /run/service/dropbear` (`:254`), sin comprobar
   sockets. El servicio se crea en `:150-159` (con `down` en `:158`) y su
   `run` genera claves de host y hace `exec dropbear -F -E -p 22`. runit crea
   `supervise/` (con `control` como FIFO) al supervisar, así que la espera es
   correcta.
2. **`capture()` / `status --json` — CERRADO.** `core-rs/src/bin/tiny-net.rs:369-390`:
   el eco va a stderr (`:370 eprintln!("$ ...")`); `cmd_status` en modo JSON
   solo imprime `render_status_json` (`:733-737`). `run_argv` (`:348-349`)
   sigue escribiendo a stdout, pero solo se usa en comandos mutantes, no en
   `status --json`. Test con parser JSON real en
   `core-rs/src/net/status.rs:373-400`.
3. **Exit codes y `--static` — CERRADO.** `check_status` (`:340-346`) y
   `run_checked` (`:363-367`) convierten fallo en código 1; se aplican en
   `cmd_up` (`:565`, `:574`, `:583`), `cmd_connect` (`:653-655`) y
   `cmd_disconnect` (`:743`). `capture` valida `output.status` (`:381-388`) y
   `cmd_scan` valida `iw scan` (`:599-604`). `up_mode` (`:546-557`) da
   prioridad a `--static` sobre `udhcpc`, con test en `:1727-1741`; `--static`
   mal formado → 2, sin `udhcpc` ni `--static` → 3.
   - NIT residual: `connect_argv` (`:270-291`) ejecuta `udhcpc` antes de
     `wait_for_association` (`:656`). Al pasar a `run_checked`, un DHCP
     prematuro puede abortar `wifi connect` con exit 1 sin llegar a esperar la
     asociación (la NIT 1 anterior sigue abierta y ahora es más visible).
4. **Perfil server — CERRADO.** `scripts/sprint4-boot/assemble-guest-root.sh:40-54`
   instala solo `SERVER_PKGS` con `TINYALPINE_MODE=server` (sin
   mesa/foot/alsa/MangoWC/seatd/htop/btop); `:94-97` exige solo binarios
   server (`iw`, `wpa_supplicant`, `runsvdir`, `sv`, `curl`, `ip`,
   `update-ca-certificates`, `dropbear`; sigue faltando `dropbearkey`, NIT 10);
   `:150-154` omite `tiny-launcher`/`tiny-panel` y `:158-166` omite MangoWC.
   `scripts/sprint7/build-unified-iso.sh` propaga `TINYALPINE_MODE`.
5. **Credenciales SSH — CERRADO, con pendiente de commit.** `rc.init:191-202`
   (worktree) monta 9p `hostshare` con `trans=virtio,version=9p2000.L` e
   instala `/root/.ssh/authorized_keys` en modo 600; la clave nunca está en el
   cmdline. Dos matices:
   - En `e8ea41a` (HEAD) el montaje está condicionado a
     `grep -q 'hostshare' /proc/cmdline` (`git show e8ea41a:...:193`). El
     comando QEMU de `REPORT-STAGE-02-SERVER-NET-SSH.md:48-50` no muestra ese
     token en el cmdline, por lo que en HEAD no se montaría salvo que el
     harness lo añada. El cambio **sin commitear** elimina esa condición (y
     añade `SSH_AUTHORIZED_KEYS_MISSING`), que es la versión funcional. Debe
     commitearse antes del merge.
   - El mount del guest no pasa `ro`; el "solo lectura" depende de que el
     export del host use `readonly=on` (no visible en la rama para esta
     prueba). Documentarlo o añadir `ro` al mount.

### Correcciones nuevas

- **coldplug virtio — CERRADO.** `core-rs/src/coldplug.rs:369` añade
  `/sys/bus/virtio/devices`; `CONFIG_VIRTIO_NET=m`
  (`kernel/configs/tinyalpine.config:260`) y `virtio_net` se clasifica como
  `Ethernet` y se permite en `server` (`coldplug.rs:73-75`, `:106`, test
  `:438`).
- **`tiny-net detect` desde `/sys/class/net` — CERRADO con NIT.**
  `tiny-net.rs:447-477` fusiona las interfaces reales con el escaneo PCI/USB;
  `core-rs/src/net/detect.rs:145-158` devuelve `Other` para
  `hwsim0`/`sit0`/`lo` y la auto-selección (`tiny-net.rs:169-199`) ya no elige
  un virtual.
  - **NIT**: en la fusión, `cmd_detect` (`tiny-net.rs:464-468`) mapea
    `InterfaceKind::Other => NetKind::Ethernet`; por tanto `hwsim0`, `sit0`,
    `br0`, `docker0` seguirían apareciendo como `ethernet` en la tabla de
    `detect` (aunque no se elijan para `up`). Filtrar `Other` o añadir
    `NetKind::Other`.

### Límites de esta revisión

- `sh -n` de `rc.init` y `assemble-guest-root.sh`: OK.
- SPDX `GPL-3.0-or-later` presente en todos los ficheros nuevos/tocados; sin
  dependencias nuevas.
- No se re-ejecutó QEMU ni se compiló Rust/musl (restricción). Las evidencias
  QEMU del reporte (`SSH :2222`, pty, `eth0` DHCP, Wi-Fi hwsim, `free -m` 32
  MB) no se verificaron en esta pasada; 32 MB está en el límite del objetivo
  (<32 MB), reconocido en `REPORT-...md:63`, y no constituye "exceso grave",
  así que no bloquea.

### Veredicto

Los 5 bloqueos previos están corregidos en el árbol actual. Quedan NITs
(commitear el cambio de `rc.init`, `Other` en `detect`, orden DHCP/asociación
en `wifi connect`, `dropbearkey`, `ro` en el 9p). Sin violación GPL, sin
indicio de fallo musl, sin panic/arranque y sin exceso grave de RAM.

**`APPROVED-WITH-NITS`**
