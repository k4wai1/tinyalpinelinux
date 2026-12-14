<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint8-real-userland`

- **Rama:** `feat/sprint8-real-userland`
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-sprint8-real-userland`
- **Commits auditados:** `git log --oneline main..HEAD` → 40 commits. Sprint 8 (17 commits): `0c084bf` (userland real + MangoWC obligatorio), `468dac4` (CI MangoWC real), `69dbd75` (smoke 512 MB), `946ea1e` (regla anti-stubs), `1b05037` (cttyhack/runit en rc.init), `eeda4ec` (deps TUI), `ac10ea4` (NIC rtl8139), `ddc0e0b` (zram dinámico + `sv`), `2adb391` (autodetección red + `up`), `7a8cc8d`/`51694c6`/`01d7589` (merges), `accc6b0`, `81f1ba2`, `3e7ac4b`, `ebbe50e`, `b8ff1ea` (TUIs full-screen). Base: `12f55ec` (merge Sprint 7).
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-14
- **Modo:** solo lectura + este informe. No se ejecutó QEMU/TCG, ni builds del kernel/MangoWC; no se hizo commit/push/checkout/reset/stash; no se modificó código (salvo este reporte). `cargo test` y `bash -n`/`sh -n` son verificaciones de solo lectura sobre elárbol (solo artefactos ignorados en `core-rs/target/`).

## Veredicto

**APPROVED-WITH-NITS**

No concurre ninguna de las cuatro causas de `BLOCKED` (`AGENTS.md:49`, regla anti-stubs en `.opencode/agents/reviewer.md:33-35`):

- **GPL-3.0-or-later:** todos los ficheros de código/scripts/docs nuevos o tocados llevan SPDX (detalle en matriz §1). El único hallazgo es un `.md` de configuración de agente (NIT-6), sin impacto en código.
- **musl:** base libre de glibc; glibc sigue aislado en extensión (`rc.init:268-296` verifica `GLIBC_IN_BASE_ABSENT_OK` / `BASE_INIT_MUSL_OK`); el único binario dinámico es MangoWC, que se construye contra musl en Alpine edge (`.github/workflows/build-artifacts.yml:106-118`).
- **Arranque/PID 1:** no hay `exec /bin/sh` ni `exit` que reemplace o termine PID 1 en `rc.init`; la consola se re-lanza en bucle y los comandos van por `setsid` (nueva sesión). No se introdujo ningún riesgo de kernel panic.
- **RAM:** `root.sqfs` se monta en solo lectura por loopback; el crecimiento de paquetes no consume RAM proporcional al tamaño. Sin exceso grave introducido por este diff.

La regla anti-stubs se cumple: **cero** marcadores `ALLOW_NO_MANGO` / `not built into this CI image` en el árbol final (`git log -S` confirma que existieron y fueron eliminados en `0c084bf`/`468dac4`), MangoWC se compila de verdad en CI, y los 4 TUIs usan `ratatui`+`crossterm` enlazados. Los NITs son de robustez/documentación; ninguno frena el merge.

## Matriz de verificación

| # | Comprobación | Resultado | Evidencia (`file:line`) |
|---|---|---|---|
| 1 | SPDX GPL-3.0-or-later en ficheros nuevos/tocados | ✅ (1 NIT doc) | `core-rs/Cargo.toml:1`, `core-rs/src/tui.rs:1`, `core-rs/src/bin/tiny-{sys,net,apk,persist}.rs:1`, `scripts/sprint8/{build-mango,run-smoke-512mb}.sh:2`, `scripts/sprint4-boot/{assemble-guest-root,rc.init}.sh:2`, `.github/workflows/build-artifacts.yml:1`, `docs/reports/REPORT-015:1`, `REVIEW-feat-sprint7-...:1`. Sin SPDX: `.opencode/agents/reviewer.md` (NIT-6, patrón preexistente en todos los agent `.md`). |
| 1b | Sin glibc en base; ratatui/crossterm = 0.27 | ✅ | `assemble-guest-root.sh:38-47` instala `musl`/`busybox-static` (sin `glibc`); `rc.init:268-296` fail-closed glibc. `core-rs/Cargo.toml:42-43` → `ratatui = "0.27"`, `crossterm = "0.27"` (rustc local 1.85 compatible). `Cargo.lock` fija versiones 0.27.x. |
| 2 | rc.init: cttyhack, runit, sin matar PID 1, `poweroff -f` | ✅ (1 NIT) | `rc.init:62-85` `run_console()` usa `setsid cttyhack /bin/sh -i` en bucle `while :` ( nunca `exec`/`exit` de PID 1); fallback `setsid /bin/sh` si no hay cttyhack (`:80-82`). `start_runsvdir()` `:87-108` (`runsvdir -P /run/service`, `RUNSVDIR_OK/FAIL`); `setup_services()` `:121-146` (`sv` vía `add_service`). `grep 'exec /bin/sh\|exit'` → ninguno; `exec` solo redirige stdout (`exec >"$fifo" 2>&1`, `:32`). `poweroff -f` en `:356` (solo `tinyalpine.smoke=1`, `:359-361`) y `:500` (arranque por defecto; las ramas interactivas `nomodeset|mode=console|shell=1` entran en `run_console` y nunca lo alcanzan, `:496-498`). NIT-7 sobre el `poweroff` del smoke. |
| 3 | tiny-sys: sin `rc-service`, zram dinámico, tests | ✅ | `grep -rn rc-service core-rs/src/bin/tiny-sys.rs` → vacío. Servicios vía `sv` en `service_argv()` `:143-152` (`sv up/down/restart/status/hup`), `service_action()` `:113-122`. Zram dinámico: `parse_zram_swaps()` `:227-240` lee `/proc/swaps`, `zram_sysfs_entries()`/`zram_device_names()` `:242-269` enumeran `/sys/block/zram*`; `cmd_zram()` `:302-346`. Tests `:904-1040` (13 tests, incl. `zram_detection_reads_swaps_and_sysfs`, `service_argv_and_validation`). |
| 4 | tiny-net: detección real, `up` Ethernet con ip+udhcpc | ✅ | `detect_interfaces()` `:180-197` lee `/sys/class/net` (excluye `lo`, detecta `device`/`wireless`); `chosen_interface()` `:206-233` autodetecta Ethernet→Wi-Fi sin asumir `wlan0`. `up_argv()` `:257-268` = `ip link set <iface> up` + `udhcpc -i <iface>`; `cmd_up()` `:396-402`. Tests de detección/planner `:1250-1340`. |
| 5 | Stubs: sin marcadores; MangoWC real; deps vs meson.build | ✅ | `grep -rn "ALLOW_NO_MANGO\|not built into this CI image" --include=*.sh/yml/rs` → vacío. `assemble-guest-root.sh:116-125` fail-closed si falta `mango`; `build-unified-iso.sh:...` rechaza `--mango` no ejecutable (commit `0c084bf`). `scripts/sprint8/build-mango.sh:23-57` clona `mangowm/mango`, `meson setup/compile`, verifica ELF con `file`. CI job `mango` `.github/workflows/build-artifacts.yml:100-129`. Dependencias del script (`:24-29`) contrastadas con `meson.build` real de upstream (v0.19.15): `wlroots-0.20 ≥0.20` → `wlroots0.20-dev` ✓; `scenefx-0.5 ≥0.5` → `scenefx-dev` ✓; `wayland-server ≥1.23.1`/`wayland-client` → `wayland-dev` ✓; `libinput ≥1.27.1` → `libinput-dev` ✓; `libdrm`, `xkbcommon`, `pcre2`, `pixman-1`, `cjson`, `pangocairo`, `glesv2` → `libdrm-dev`, `libxkbcommon-dev`, `pcre2-dev`, `pixman-dev`, `cjson-dev`, `pango-dev`, `cairo-dev`, `mesa-dev` ✓; `xwayland` desactivado si el checkout declara la opción (`:36-41`), evitando deps XCB. Paquetes del sprint presentes en `assemble-guest-root.sh:40-47` (foot, htop, btop, runit, iw, wpa_supplicant, wireless-regdb, iproute2, squashfs-tools, ca-certificates, curl) y repositorios oficiales v3.22 en `:54-59`. |
| 6 | TUIs reales en 4 binarios; sin menú `1=… 2=…` | ✅ | `grep -rln ratatui\|crossterm` → los 4: `tiny-apk.rs`, `tiny-net.rs`, `tiny-persist.rs`, `tiny-sys.rs`. Imports reales p. ej. `tiny-sys.rs:22-29`, `tiny-net.rs:21-28`; `draw()` con `Frame`/`Layout`/`List`/`Paragraph` (`tiny-sys.rs:726-835`, `tiny-net.rs:947-...`); helper compartido `core-rs/src/tui.rs` (`TerminalGuard`, `Filter`, `draw_menu`, `draw_confirm`). Las búsquedas de menú numerado por stdin solo devuelven índices de código (`.get(1)`, `(index+1)`), ningún menú `1=`/`2=` ni `read_line` de opciones. CLI conservada (`dispatch()` en cada bin; `tui` es un subcomando opcional). |
| 7 | Tests + sintaxis de scripts | ✅ | `cargo test --manifest-path core-rs/Cargo.toml`: **135 passed, 0 failed** (11 init + 77 tiny-apk + 13 tiny-sys + 21 tiny-persist + 13 shared/tui helpers). `bash -n`/`sh -n` de los 18 scripts tocados: todos OK. Los dos falsos positivos iniciales (`iso-builder/build-initramfs.sh`, `kernel/build.sh`) son `#!/usr/bin/env bash` (arrays `( )`); `bash -n` confirma sintaxis correcta. |
| 8 | RAM/tamaño y riesgos abiertos | ✅ (NITs 3-5) | `root.sqfs` ≈ 99 MB comprimido (`REPORT-014:196`) montado `ro` por loopback (`rc.init:205-216` demo, integración en `init-media.sh`), por lo que el incremento de paquetes no incrementa RAM residente. Base en reposo 25–26 MB (`REPORT-015:251-252,284-286`). Riesgos documentados: ABI edge-vs-v3.22 (NIT-3), dockerd dual path (NIT-4), `sv` ausente en roots personalizados (mitigado: `command -v` en `rc.init:90,349,397`; NIT-1). |

## Regla anti-stubs: inventario de herramientas externas

Todo comando externo invocado por los binarios del `root.sqfs` está incluido en el rootfs:

| Herramienta | Invocada en | Presente en root.sqfs |
|---|---|---|
| `iw`, `wpa_supplicant`, `wpa_cli` | `tiny-net.rs:235-241,270-300` | paquete `iw`/`wpa_supplicant` (`assemble:42`, verificado `:65-66`); `wpa_cli` del mismo paquete |
| `ip`, `udhcpc` | `tiny-net.rs:243-268` | `iproute2` (verificado `/sbin/ip` `:67`); `udhcpc` applet busybox (`assemble:131-149`) |
| `sv` | `tiny-sys.rs:147-151`, `rc.init:141,350,400` | paquete `runit` (`assemble:41`, `runsvdir` verificado `:66`) |
| `poweroff`, `reboot` | `tiny-sys.rs:547-553`, `rc.init:356,500` | busybox applet / util-linux (`assemble:41`) |
| `tiny-persist`, `curl` | `tiny-sys.rs:154-164`, `tiny-apk.rs:1173` | instalados en `:110-112` / paquete `curl` (`:43`, verificado `:67`) |
| `mango`, `foot`, `seatd`, `udevadm/udevd` | `rc.init:379-453` | `assemble:41-47,116-125,85-105` |
| `mksquashfs`, `runsvdir`, `htop`, `btop`, `update-ca-certificates` | scripts / verificación | fail-closed en `assemble:63-79` |

No se detectó ningún binario que sea script de texto o stub.

## Riesgos abiertos y NITs

- **NIT-1 (robustez anti-stub):** `scripts/sprint4-boot/assemble-guest-root.sh:65-67` verifica `foot, htop, btop, iw, wpa_supplicant, mksquashfs, runsvdir, curl, ip, update-ca-certificates` pero omite `sv`, `wpa_cli`, `udhcpc`, `poweroff`, `reboot`, `cttyhack` y `seatd`. Todos llegan vía `runit`/`wpa_supplicant`/busybox/eudev/foot-seatd, pero no están cubiertos por el fail-closed. Sugerencia: añadirlos al bucle.
- **NIT-2 (latente):** `scripts/sprint4-boot/rc.init:140-143` crea `/run/service/dockerd/check` con contenido `exec sv check dockerd`. `sv check` ejecuta el script `check` del servicio, por lo que una llamada futura a `sv check dockerd` reentraría en el mismo script (recursión). Ninguna ruta actual lo invoca (`tiny-sys` usa `sv status`, `rc.init` usa `sv status`), pero conviene sustituirlo por una comprobación de socket (`test -S /run/docker.sock`) o `sv status`.
- **NIT-3 (ABI):** `assemble-guest-root.sh:24-27` construye con repositorios `v3.22` + `edge` (para `wlroots0.20`/`scenefx-0.5`), pero `:54-59` publica en el guest solo `v3.22` estable (edge comentado). Un `apk add` en caliente podría resolver `wlroots`/`scenefx` de rama distinta a la enlazada en `mango`. Riesgo reconocido en `:50-52`; documentar o fijar versiones.
- **NIT-4 (supervisión dockerd):** existen dos caminos de arranque: el servicio runsv `dockerd` (down por defecto, `rc.init:137-145`, arrancable con `sv up dockerd` desde `tiny-sys`) y el activador lazy `tiny-docker-activate` del hook Sprint 7 (`scripts/sprint7/guest-hooks.sh:80-101`). Si se usan simultáneamente pueden aparecer dos `dockerd`. Unificar en el siguiente sprint.
- **NIT-5 (métrica RAM):** `REPORT-014:363,411-419` registra `mango VmRSS 145564 kB`, por encima del presupuesto de 130 MB, con la salvedad metodológica de que la métrica normativa es `free -m used` (~79 MB) y `VmRSS` no es comparable. No es regresión de este diff (root.sqfs es `ro`), pero conviene reiterar la aclaración en un reporte Sprint 8.
- **NIT-6 (SPDX doc):** `.opencode/agents/reviewer.md` fue tocado en `946ea1e` para añadir la regla anti-stubs (`:33-35`) y no lleva cabecera SPDX. Es coherente con `builder.md`/`context-auditor.md` (tampoco la tienen); añadir `<!-- SPDX-License-Identifier: GPL-3.0-or-later -->` sería loable, pero no afecta a código.
- **NIT-7 (claridad):** `poweroff -f` en `rc.init:356` se ejecuta bajo el flag `tinyalpine.smoke=1`, no literalmente «solo en el arranque sin flags». Es comportamiento de CI intencionado (`run-smoke-512mb.sh:35,42` espera `SMOKE_DONE`); documentar la excepción.

## Conclusión

Rama apta para merge a `integration` con `Review-Status: APPROVED-WITH-NITS`. Los NITs se encolan para el siguiente sprint; ninguno activa `BLOCKED`.

Review-Status: APPROVED-WITH-NITS
Agent-Role: reviewer
Agent-Model: hy4
