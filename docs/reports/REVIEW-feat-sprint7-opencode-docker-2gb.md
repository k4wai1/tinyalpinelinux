<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint7-opencode-docker-2gb`

- **Rama:** `feat/sprint7-opencode-docker-2gb`
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-sprint7-opencode-docker-2gb`
- **Commits auditados:** `f412c40` (docs), `9d584f8` (feat: r8169 + iso_file loopback + losetup + xorriso)
- **Base declarada:** `c2b4fb2` (merge Sprint 6); el branch incluye además `b8035c3` (BPF/cgroup-bpf)
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-14
- **Modo:** solo lectura + este informe. No se ejecutó QEMU/TCG, ni builds del kernel/Rust; no se hizo commit/push/checkout/reset/stash; no se modificó código.

## Veredicto

**APPROVED-WITH-NITS**

No concurre ninguna de las cuatro causas de `BLOCKED` definidas en `AGENTS.md:49`: no hay violación GPL-3.0-or-later, no hay cambio que rompa la compilación musl, no se detecta fallo de arranque/kernel panic introducido por este diff (el camino directo USB `dd`/CD queda intacto) y el incremento de RAM es despreciable (unos cientos de KB de módulos en el initramfs; las extensiones pesadas siguen siendo SquashFS montadas en solo lectura). Los NITs son de robustez y documentación; ninguno frena el merge.

## Matriz de verificación

| # | Comprobación | Resultado | Evidencia |
|---|---|---|---|
| 1 | SPDX GPL-3.0-or-later en scripts/docs tocados | ✅ | Los 5 ficheros tocados llevan cabecera SPDX: `init-media.sh:2`, `build-initramfs.sh:2`, `build-unified-iso.sh:2`, `build-artifacts.yml:1`, `REPORT-015:1`. |
| 2 | Sin API key ni host privado versionado | ✅ | `bash scripts/sprint7/test-no-secrets.sh` → `clean (173 tracked files scanned)`, exit 0. `git grep` repo-wide: solo aparecen **nombres** de variable (`OPUNL_API_KEY`, `OPUNL_BASE_URL`, …) en `scripts/sprint7/guest-hooks.sh:172-336` y en el propio test (`scripts/sprint7/test-no-secrets.sh:23-25`); ningún valor, token `sk-` ni el host del endpoint (`<endpoint-host>`). En `REPORT-015` el endpoint está redactado como `<endpoint-host>` (`:38`, `:208-209`). No se imprimió ningún valor sensible. |
| 3 | `iso-builder/initramfs/init-media.sh` | ✅ con NITs | Ver detalle below. Parseo `iso_file` en `:20-27`; montaje ext4/ext2/vfat `ro` en `:67-72`; `losetup -r` en `:77`; ISO9660 `ro` + `/media/ext` en `:78`; limpieza loop+umount en `:82-86`; fallback `/dev/sdX`/`/dev/sr0` intacto en `:96-110`; bind `/media/ext → /ext` en `:117`. |
| 4 | `scripts/sprint7/build-unified-iso.sh` | ✅ con NIT | Resolución `lib/modules` en `:203-208` (añade `usbcore …, r8169`); `find … -name "$m.ko.zst"` + `[ -n "$f" ] && MODULES+=` en `:205-206` — verificado que con `set -euo pipefail` un módulo ausente **no** aborta (comprobado con un snippet aislado, exit 0). `CONFIG_R8169=m` en `kernel/configs/tinyalpine.config:147`. El formato `.ko.zst` es correcto: `CONFIG_MODULE_COMPRESS_ZSTD=y` (`kernel/configs/tinyalpine.config:244`). |
| 5 | `iso-builder/build-initramfs.sh` | ✅ | Applet `losetup` añadido en `:115`. `install_modules` (`:151-174`) y `verify_archive` (`:216-224`) siguen comprobando cada `.ko`/`.ko.zst` en `/lib/modules/tinyalpine/<name>`; sin regresión. Verificado con el busybox real del sprint (`BusyBox v1.37.0`, `/home/usb/tmp/sprint7/boot/busybox.static`) que `losetup` admite `-f`, `-r` y `-d`. |
| 6 | `.github/workflows/build-artifacts.yml` | ✅ con NIT | Job `iso` con `needs: [kernel, rust]` (`:99-103`); `xorriso` instalado en `:107-108` **antes** de la verificación `:178-184`; argumentos a `build-unified-iso.sh` correctos en `:168-176`; artefactos `tinyalpine-unified-iso` con ISO+sha256+manifiesto en `:186-195`. Riesgo menor de trigger (NIT-3). |
| 7 | RAM/tamaño y regresiones Sprint 6/7 | ✅ | Único delta persistente: symlink de applet `losetup` y unos pocos `.ko.zst` (r8169 ≈ centenas de KB) dentro del initramfs. `CONFIG_MII=y`, `CONFIG_PHYLIB=y`, `CONFIG_MDIO_BUS=y` en el config compilado (`/home/usb/tmp/sprint4/kernel-scratch/out/config-6.18.67-x86_64:1887,2145-2146`), luego `r8169.ko` carga sin módulos extra. Docker (≈69 MiB) y OpenCode (≈119 MiB) siguen como capas SquashFS medium, no en `/` ni en RAM; reposo 25–26 MB según `REPORT-015:251-252,284-286`. Sin regresión frente a Sprint 6. |
| 8 | Coherencia de `REPORT-015` | ✅ con NIT | Endpoint redactado (`:38`, `:208-209`); evidencia honesta (prueba real de API cancelada por congelación del host bajo TCG, `:17-20`, `:213`); sección bare-metal completa (`:335-368`) con `dd` y con GRUB `loopback`+`iso_file=`; secretos descritos como fuera de git y vía 9p RO (`:47-50`, `:179-185`). NIT de staleness en `:46`. |

## Detalle: `init-media.sh` (punto 3)

- El parseo de `/proc/cmdline` (`:21-27`) se hace después de montar `/proc` (`:15`), que es necesario porque el script original no lo montaba. El bucle `case "$arg" in iso_file=*)` acepta la última ocurrencia, coherente con la línea simple que genera GRUB.
- `attach_iso_file` (`:61-89`) itera particiones con los globs `/dev/sd?[0-9]* /dev/vd?[0-9]* /dev/nvme?n?p[0-9]*` (`:64`). En `sh` (busybox ash), si un patrón no coincide queda literal y `[ -b "$part" ]` lo descarta: seguro. Prueba ext4 → ext2 → vfat con `-o ro` (`:67`); no se corrompe el medio.
- La ruta del fichero se construye como `"/host$iso_file"` (`:74`, `:77`). Con el ejemplo documentado (`iso_file=/boot/tinyalpine/tinyalpine.iso`, `REPORT-015:349,359`) resolve a `/host/boot/...`: correcto. Ver NIT-1 para paths relativos.
- `losetup -f` (`:75`) con fallback `/dev/loop0` (`:76`), `losetup -r` (`:77`) y montaje ISO9660 `ro` validando `/media/ext` (`:78`). Si falla el montaje ISO, se desmonta `/media` y se libera el loop (`:82-83`); si no está el fichero o falla el montaje de partición, se desmonta `/host` (`:86`). No hay fuga de loop en la ruta de error.
- **Arranque directo intacto:** sin `iso_file=`, `attach_iso_file` no se invoca (`:92-94`), `found` sigue 0 y el bucle `while [ "$found" -ne 1 ] && [ "$tries" -lt 30 ]` (`:96`) se comporta igual que el original; la única diferencia semántica es la condición `found -ne 1`, que es redundante en ausencia del parámetro. El `dd` a USB y el CD (`/dev/sr0`) siguen detectándose por ISO9660 en `:97-105`.

## Detalle: CI (punto 6)

- `build-unified-iso.sh` se ejecuta dentro de `alpine:3.22` y allí instala `xorriso` (`build-unified-iso.sh:150-154`); el `xorriso` del runner (`:107-108`) se usa solo para `-report_el_torito` (`:183`). Sin ordenación inversa.
- Los mounts se mapean con la misma ruta absoluta dentro del contenedor (`build-unified-iso.sh:226-251`), y `MODULES_DIR` se deriva del tarball dentro del contenedor (`:164-166`) bajo `SCRATCH`, que sí está montado (`:237`). Por tanto los `--module` autodetectados son legibles por `build-iso.sh`.
- Auto-detección de config: `find … -name 'config-*' -print -quit` (`:162`) coincide con `boot/config-${VERSION}-${ARCH}` generado por `kernel/build.sh:425,468`. Los módulos están en `lib/modules/...` del tarball. Riesgo bajo de fallo del job por rutas.

## NITs priorizados

- **NIT-1 (P1 – robustez del arranque loopback):** `iso-builder/initramfs/init-media.sh:74,77` asume que `iso_file` empieza por `/`. Un valor relativo produciría `/hostruta/...`, no encontraría el fichero y caería al shell (`:112-115`) sin pista clara. Normalizar con `case "$iso_file" in /*) ;; *) iso_file="/$iso_file" ;; esac` tras el parseo (`:27`). La documentación usa rutas absolutas, por lo que no es un fallo del commit actual.
- **NIT-2 (P2 – degradación silenciosa):** `scripts/sprint7/build-unified-iso.sh:205` solo busca `$m.ko.zst`; `[ -n "$f" ] && MODULES+=("$f")` (`:206`) omite sin avisar. Con `CONFIG_MODULE_COMPRESS_ZSTD=y` es correcto, pero con un `--modules-dir` de módulos sin comprimir el ISO resultante se quedaría sin `r8169` y sin red cableada en bare-metal. Añadir búsqueda de `$m.ko` y un `warn` explícito si `r8169` no se resuelve.
- **NIT-3 (P2 – CI/docs):** `.github/workflows/build-artifacts.yml:18-20` dispara `push` solo contra `feat/ci-build` (más `workflow_dispatch`): un merge a `integration`/`main` no validará el job `iso`. Añadir esas ramas o documentar `gh workflow run build-artifacts.yml --ref <rama>`. En coherencia, `REPORT-015:46` dice «Aún no ejecutado» aunque el run `49290170500` ya está en curso; actualizar el estado cuando termine.
- **NIT-4 (P3):** `iso-builder/initramfs/init-media.sh:75-76` intenta un único `losetup -r` sobre `/dev/loop0` si `losetup -f` falla; si `loop0` está ocupado, se descarta el arranque loopback. Probar unos pocos dispositivos antes de caer al fallback.
- **NIT-5 (P3):** `iso-builder/initramfs/init-media.sh:22` usa `for arg in $(cat /proc/cmdline)` (word-splitting); rutas `iso_file` con espacios no son soportadas. Aceptable para GRUB, pero documentarlo.
- **NIT-6 (P3 – claridad documental):** `REPORT-015:275` agrupa «sin veth/bridge ni USER_NS» entre las limitaciones del *kernel provisional*, mientras `:122` lista `USER_NS` como `=y` en el fragmento (confirmado en `kernel/configs/tinyalpine.config:173`). Es compatible (provisional vs. CI), pero conviene explicitar «kernel provisional Sprint 4» en `:275` para evitar la aparente contradicción.

## Notas finales

- La prueba real de la API externa está honestamente marcada como cancelada (`REPORT-015:17-20,203-214`); no se afirma un `OPENCODE_API_OK` inexistente. El endpoint versionado es solo el placeholder `<endpoint-host>`.
- Los marcadores `DOCKER_PULL_OK` y `USB_PERSIST_COLD_RESTORE_OK` se presentan con sus hashes/tamaños y se atribuyen a la ISO provisional; el reporte no sobredice `docker run`, que sigue supeditado al kernel de CI (`REPORT-015:97-125,273-286`). Coherente.
- No se ejecutó QEMU ni ningún build pesado, conforme a las restricciones; la validación de arranque real con el kernel de CI queda para el run `49290170500`, tal como indica el propio reporte.

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4

---

## Addendum — commits `1bd8774` / `2915abb`

**Veredicto del delta: APPROVED-WITH-NITS.** No aparece ninguna causa de `BLOCKED`: ni GPL, ni musl, ni fallo de arranque introducido, ni exceso grave de RAM. Solo lectura; sin QEMU/TCG ni builds.

- **Símbolos y dependencias 6.18 (✅):** `kernel/configs/tinyalpine.config:139,157-160,167-179`. `IP_NF_IPTABLES_LEGACY=y` (`:168`) queda cubierto por `NETFILTER_XTABLES_LEGACY=y` (`:158`) e `IP_NF_IPTABLES=y` (`:167`), de modo que `IP_NF_FILTER/NAT/MANGLE` (`:169-171`) vuelven a satisfacerse. `NF_TABLES_INET=y` (`:177`) depende de `IPV6=y` (`:139`); `NF_TABLES_IPV4/IPV6` (`:175-176`) y `NFT_NAT` (`:178`) tienen `NF_TABLES=y`, `NF_NAT=y`/`NF_CONNTRACK=y` (`:159-160,174`). El `.config` 6.18.67 compilado antes ya mostraba `IPV6` y `NETFILTER_XTABLES_LEGACY` como símbolos conocidos (`/home/usb/tmp/sprint4/kernel-scratch/out/config-6.18.67-x86_64:1141,1177`); no hay claves duplicadas en el fragmento. `generate_config` (`kernel/build.sh:423-429`) ejecuta `merge_config -m` → `olddefconfig` → `assert_config`, así que el juego completo se conserva antes de compilar.
- **Invariantes y sintaxis (✅):** las mismas 5 claves nuevas en `check_mode` (`kernel/build.sh:204-208`) y en `assert_config` (`:357-361`); `bash -n` pasa en `kernel/build.sh`, `scripts/sprint7/build-unified-iso.sh`, `iso-builder/build-initramfs.sh`, `iso-builder/initramfs/init-media.sh` y `scripts/sprint7/test-no-secrets.sh`, y `dash -n` en `init-media.sh`. `docs/reports/REPORT-015-opencode-docker-and-usb-persist.md:268-281` documenta con honestidad el fallo del run `49290170500`.
- **Normalización y módulos (✅):** `case "$iso_file" in ""|/*) ;; *) iso_file="/$iso_file" ;; esac` (`init-media.sh:28-32`) deja intactas rutas absolutas y el valor vacío, y solo prefija `/` a rutas relativas; los globs de partición (`:69`) no se tocan. El fallback `.ko` (`:206-207`) solo se busca si no existe `.ko.zst`, así que **no duplica** módulos; el aviso de `r8169` es no fatal (`:211-213`). Residual P3 preexistente (no del delta): si se pasa `--module` y `MODULES_DIR` contiene el mismo módulo, `iso-builder/build-initramfs.sh:166` rechazaría el duplicado; en CI no se pasa `--module`.
- **Secretos (✅):** `bash scripts/sprint7/test-no-secrets.sh` → `clean (174 tracked files scanned)`, exit 0; sin host ni clave versionados, endpoint sigue redactado.
- **Arranque/RAM (✅):** sin `iso_file=`, el normalizador es un no-op y el camino `dd`/CD sigue igual (`:80,96-110`). `IPV6=y` añade una huella pequeña al kernel, muy por debajo del presupuesto de 130 MB; las extensiones siguen siendo SquashFS de solo lectura.

Siguen abiertos los NITs P2/P3 de la revisión anterior: trigger de CI restringido a `feat/ci-build` (`.github/workflows/build-artifacts.yml:18-20`), único fallback `/dev/loop0` (`init-media.sh:80-81`), word-splitting en `/proc/cmdline` (`:22`) y claridad de `REPORT-015:288`. Ninguno bloquea el merge; la validación real (`veth`/`bridge`, `docker run`) queda para el rerun de CI.

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4

---

## Addendum — commit `610b507`

**Veredicto del delta: APPROVED-WITH-NITS.** Sin BLOCKED (ni GPL, ni musl, ni fallo de arranque por defecto, ni RAM). Solo lectura; sin QEMU/TCG ni builds.

- **SPDX y sintaxis (✅):** `scripts/sprint4-boot/rc.init:2` conserva `SPDX-License-Identifier: GPL-3.0-or-later`; `sh -n` pasa en `rc.init` y en `scripts/sprint7/guest-hooks.sh`.
- **Shell como PID 1 (✅ con NIT P3):** `rc.init:3` indica que corre como PID 1; `exec /bin/sh` (`:311`) sustituye al proceso sin dejar huérfanos: el único job previo en segundo plano (`tiny-apk … holder`, `:113`) ya se esperó en `:128`, y `seatd`/sesión/`foot` solo existen en la rama desktop (`:195-304`), inalcanzable con `shell=1`. El bloque está dentro del `else` de `tinyalpine.desktop=1` (`:195`, `:305-314`), así que el escritorio conserva prioridad; `/bin/sh → busybox` existe en el root (`/home/usb/tmp/sprint7/stage-root/bin/sh`). NIT: si el usuario escribe `exit`, termina PID 1 y el kernel haría panic; un bucle `while :; do /bin/sh; done` lo evitaría.
- **nopersist (✅ con NIT P2):** `:185-186` imprime `USB_PERSIST_DISABLED` y omite `sprint7_usb_cold` (`:191`); la rama explícita `tinyalpine.usb.persist=save` (`:187-188`) sigue intacta si se usa sola. NIT: al anteponer `nopersist` al `elif`, si se pasan **ambos** flags se suprime también el guardado, mientras `REPORT-015:447-448` solo promete saltar la restauración; conviene o bien permitir `save` explícito, o documentarlo.
- **Regresiones (✅):** sin flags, la rama texto mantiene `BOOT_TEXT_OK` → `sync` → `poweroff -f` (`:307,313-314`); `nomodeset loglevel=7` son parámetros del kernel que solo se reflejan en el eco de cmdline (`:23`), sin lógica que cambiar. Sin impacto de RAM.
- **Secretos y documento (✅):** `bash scripts/sprint7/test-no-secrets.sh` → `clean (174 tracked files scanned)`, exit 0. `REPORT-015:441-453` describe los cuatro modos de forma coherente con el código, salvo el NIT P2 y la frase «Estas dos primeras opciones» en `:451` (en la lista son la 2.ª y 3.ª), que merece precisarse.

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4

---

## Addendum — commit `1b83feb`

**Veredicto del delta: APPROVED-WITH-NITS.** Sin BLOCKED; no introduce NITs nuevos (solo reaparece el P3 ya conocido en el nuevo `exec`). Solo lectura; sin QEMU/TCG ni builds.

- **Alcance y sintaxis (✅):** `sh -n scripts/sprint4-boot/rc.init` pasa. El `exec /bin/sh` (`:304`) está dentro del `else` de `if [ -n "$sock" ]` (`:297`), es decir, solo tras `DESKTOP_FAIL: no Wayland socket` (`:298`); `DESKTOP_READY` (`:296`) y el hold `while :; do sleep 3600; done` (`:307-308`) quedan intactos para el arnés de QEMU. Sin `shell=1` no se dispara (`:302-305`). La rama sin flags (`:310-318`) sigue siendo `BOOT_TEXT_OK` → `poweroff -f`.
- **PID 1 (✅ con NIT P3 previo):** `exec` sustituye a PID 1 sin dejar huérfanos: `seatd`/sesión, si existen, pasan a ser hijos del nuevo shell. El NIT ya señalado sigue vigente en ambos `exec` (`:304`, `:315`): un `exit` del usuario termina PID 1 y podría provocar panic; no afecta al arranque por defecto ni al hold del harness.
- **Secretos y documento (✅):** `test-no-secrets.sh` → `clean (174 tracked files scanned)`, exit 0. `REPORT-015:441-452` describe el fallback `DESKTOP_FALLBACK_CONSOLE` y advierte del stub de MangoWC instalado por `TINYALPINE_ALLOW_NO_MANGO=1` (`scripts/sprint7/build-unified-iso.sh:194`), coherente con el código. Además `REPORT-015:450-452` ya documenta que `nopersist` suprime también el guardado, cerrando el NIT P2 del addendum anterior.

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4

---

## Addendum — commit `b6f53d3`

**Veredicto del delta: APPROVED-WITH-NITS.** Sin BLOCKED: no hay GPL, musl, panic/fallo de arranque (al contrario, evita caer al shell) ni RAM excesiva. Solo lectura; sin QEMU/TCG ni builds.

- **Sintaxis/POSIX (✅):** `sh -n` y `dash -n` pasan. `iso_uuid=` se extrae con `${arg#iso_uuid=}` (`:26`); `findfs "UUID=$iso_uuid"` (`:103`) anida correctamente las comillas dentro de `$(...)`; no se usa `local` y las variables globales (`part`, `mounted`, `loop`) no colisionan. Los applets `findfs`, `blkid` y `losetup` están presentes en el initramfs (`iso-builder/build-initramfs.sh:115`).
- **UUID y reintento (✅):** `attach_iso_file` (`:99-112`) prueba `findfs UUID=...` y, si no resolver o falla, escanea todas las particiones (`:108-110`). `try_attach_part` (`:69-94`) desmonta `/host` en **todos** los caminos de fallo (`:92`) y libera `/media` + el loop si el ISO no sirve (`:88-89`); en éxito deja `/host` montado y `/media/ext` disponible (`:84-86`) para el bind de `:144`. El bucle reintenta `attach_iso_file` al inicio de cada pasada (`:121-123`) hasta 60 iteraciones con `sleep 1` (`:120,136`), por lo que una partición que aparece tarde se acaba resolviendo con retorno 0.
- **Sin regresiones (✅):** sin `iso_file=`, no se llama a `attach_iso_file` y la detección directa `/dev/sr0`/`/dev/sdX` por ISO9660 sigue intacta (`:124-133`); el bucle está acotado a 60, sin colgas infinitas, y no cambia el consumo de RAM.
- **Secretos y documento (✅):** `test-no-secrets.sh` → `clean (174 tracked files scanned)`, exit 0. `REPORT-015:403-428` documenta `iso_uuid`, el reintento de 60 s y actualiza el ejemplo GRUB (`insmod loopback`, `iso_uuid=…`), coherente con el código. NIT P3: el reporte cita dos instaladores distintos (`install-tinyalpine-grub.sh` en `:428` e `install-loopback-grub.sh` en `:440`, ambos solo en `/home/usb/tmp/sprint7/loopback/`); conviene señalar cuál es el vigente. Persisten los P3 ya registrados: único fallback `/dev/loop0` (`:81-82`), word-splitting en `/proc/cmdline` (`:23`) y `exit` del shell como PID 1.

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4

---

## Addendum — commit `daf0d65`

**Veredicto del delta: APPROVED-WITH-NITS.** Sin BLOCKED: el cambio **elimina** la causa del panic (no queda `exec /bin/sh` desde PID 1), no toca GPL/musl y no añade RAM. Solo lectura; sin QEMU/TCG ni builds.

- **PID 1 (✅, cierra el P3 anterior):** no hay ningún `exec /bin/sh` ni `exit` como comando; los únicos `exec` son redirecciones (`rc.init:32,36`) y el único `poweroff -f` sigue siendo el arranque sin flags del harness (`:386`). `run_console` (`:65-83`) lanza `setsid /bin/sh -i <tty >tty` dentro de `while :; do …; sleep 1; done` (`:75-82`), con fallback a `/dev/console` (`:69`); si el shell sale, se reinicia y PID 1 nunca muere. El fan-out FIFO+`tee` (`:21-38`) duplica salida a tty0 y ttyS0 y cae a `/dev/console` si faltan FIFO/herramientas (`:36`). `sh -n` pasa y el SPDX sigue en `rc.init:2`.
- **Wayland/desktop (✅):** la rama desktop exige `desktop=1` y excluye `nomodeset`/`mode=console` (`:263-264`); `DESKTOP_FAIL` y la salida de la sesión (`wait "$SESSION_PID"`, `:376-378`) van a `run_console` sin bucle infinito de logs. `nomodeset`/`mode=console` caen en la rama texto (`:379-383`) y abren tty1; el desktop normal no se rompe.
- **TAPERSIST y pruebas (✅):** `has_tapersist` (`:54-60`) comprueba particiones con `blkid` antes de restaurar (`:256-259`); si `blkid` no existe o no hay `TAPERSIST`, devuelve 1 y se evita el wait de 20 s sin afectar al arranque. Las autopruebas largas solo se omiten con flags interactivos (`:44-46,116`), por lo que el harness sin flags mantiene `BOOT_TEXT_OK` + `poweroff`.
- **Secretos y documento (✅):** `test-no-secrets.sh` → `clean (174 tracked files scanned)`; `REPORT-015:446-480` describe los modos, el bucle de consola y el fan-out de forma coherente. NIT P2: `:468` afirma que las entradas usan `console=ttyS0,115200 console=tty0` (tty0 preferido), pero el ejemplo GRUB de `:421` sigue con `console=tty0 console=ttyS0,115200` (ttyS0 preferido); conviene alinearlos para que el fallback `/dev/console` llegue a la pantalla. NITs P3: el fallback a `/dev/console` solo se activa si falla `mkfifo`/herramientas, no si `tee` no puede abrir un tty (`:29-34`); `setsid` no figura en la lista de applets del initramfs (`build-initramfs.sh:115`), aunque hay fallback directo (`:79`); `has_tapersist` solo mira `/dev/sd?1` (`:55`).

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4
