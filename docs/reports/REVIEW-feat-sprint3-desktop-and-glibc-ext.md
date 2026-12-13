<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint3-desktop-and-glibc-ext`

- **Rama:** `feat/sprint3-desktop-and-glibc-ext` (base `main` @ `e832c3b`)
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-sprint3-desktop-and-glibc-ext`
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-13
- **Commits auditados:** `e830cca`, `f0fc7ac`, `6067a1b`, `8bf348d`, `c222adb`, `038c008`
- **Toolchain de verificación:** Rust 1.85.0 + `rust-std musl` en
  `/home/usb/.cache/tinyalpine-rust/prefix-gnu`; Docker con `alpine:3.22` (ya
  presente, sin redesargas). Árbol de trabajo limpio; sin push/checkout/merge.

---

## 1. Checklist de auditoría (evidencia `archivo:línea`)

| # | Comprobación | Resultado | Evidencia |
|---|---|---|---|
| 1 | Caps Lock usa el bit XKB **Lock** (`1<<1`), no Shift | ✅ | `desktop/tiny-ui/src/keymap.rs:44-47` (`SHIFT=1<<0`, `LOCK=1<<1`), `:53` (`caps = locked & Self::LOCK`). Antes: `locked & Self::SHIFT` (diff `keymap.rs`). |
| 1b | Tests de `Modifiers::apply()` fijan el bit correcto | ✅ | `desktop/tiny-ui/src/keymap.rs:184-201` (Shift deprimido ≠ Caps; `LOCK` bloqueado ⇒ Caps; bit 0 bloqueado ≠ Caps) y `:203-212`. |
| 2 | `REPORT-007` sin referencia inexistente a `layer_rule`, coherente con `config.conf` | ✅ | `docs/reports/REPORT-007-wayland-desktop.md:224-225` describe `layer_animations=0`, `layer_shadows=0`, `blur_layer=0`; `desktop/mangowc/config.conf:17,19,21` confirma las tres directivas. Diff puntual de 1 línea → 2. |
| 3 | Entradas `tiny-{apk,persist,net,sys}` válidas, `foot -e`, sin rutas inexistentes | ✅ | `desktop/applications/tiny-{apk,persist,net,sys}.desktop:7` (`Exec=foot -e <id>`), `:9` (`Terminal=false`), `:3` (`Type=Application`); sin `TryExec`/rutas absolutas. Test de las 4 entradas reales: `desktop/tiny-launcher/src/desktop.rs:315-331`. Instalación: `desktop/packaging/install-applications.sh:15-26`. |
| 3b | Sin regresiones launcher/panel (parseo refactorizado) | ✅ | Diff `desktop/tiny-launcher/src/desktop.rs`: `parse_file` delega en `parse_desktop(text, id)`; comportamiento idéntico. 6+2 tests launcher/panel pasan (§2). |
| 4 | Base 100 % musl NO gana glibc; loader dentro de la extensión, perezoso, 0 MB en reposo | ✅ | `extensions/glibc-loader/build-glibc-loader.sh:6-10,171-235` (todo bajo `$STAGE/opt/glibc`, jamás se copia a `/`); `rootfs/usr/bin/glibc-exec:21-36` (resuelve su raíz y ejecuta `ld-linux --library-path` explícitamente); `rootfs/etc/tinyalpine/extensions/glibc-loader.env:5-9` (`boot_processes=0`, `idle_rss_bytes=0`). Sin preload, sin `LD_LIBRARY_PATH` global, sin daemon, sin `PATH` modificado. Mecanismo = *interpreter wrapper* explícito y acotado al proceso hijo. |
| 4b | No se commitean loader ni imagen; solo receta/scripts | ✅ | `git ls-tree -r -l HEAD`: **0 blobs > 1 MB**; `git diff --numstat main..HEAD`: **0 binarios**. Artefactos solo en `/tmp/opencode/...` y `/home/usb/tmp/...`. |
| 5 | Brave: SHA-256 verificado, locales ES/EN, caché fuera de tmpfs, ondemand/ephemeral | ✅ | `extensions/brave-origin/manifest.env:8-20` (pin + SHA + `.sha256` + `KEEP_LOCALES`); `build-brave-origin.sh:94-99` (descarga/verifica/cruza), `:119-155` (recorte), `:194-221` (check interpreter + `needed.txt`), `:236-241` (sqfs); wrapper `:43-62` (loader); `:65-93` (rechaza `/tmp`,`/run`,`/dev/shm` y `fstype=tmpfs\|ramfs`); `:106-118` (`--disk-cache-size`, `--ozone-platform=wayland`). |
| 5b | No se commitea binario (321 MB) ni sqfs (167 MB) | ✅ | Verificado en §4: `git ls-tree` sin blobs grandes; binario 321,711,424 B y sqfs 167,346,176 B solo en scratch. |
| 5c | Licencias: Brave MPL-2.0 separado/no relicenciado; gcc/glibc separados; SPDX solo para código propio | ✅ | `extensions/brave-origin/rootfs/usr/share/licenses/brave-origin/README:5-23` (aggregation, "no relicensed", MPL-2.0 + partes propietarias, copyright no reclamado); `extensions/README.md:101-108` (glibc/libstdc++/libgcc como componente separado); `extensions/glibc-loader/README.md:82-88` (LGPL-2.1+/GPL-3.0+ con excepción de runtime, "nothing linked"). SPDX GPL-3.0-or-later presente en **todos** los 26 archivos del diff (barrido `grep`: 0 faltantes). |
| 5d | RAM: base idle ≤130 MB, escritorio ≤45 MB, Brave en reposo 0 MB | ✅ | Sin procesos/servicios nuevos en base ni en escritorio; `brave-origin.desktop:1-14` sin `Autostart`, wrapper solo se ejecuta al invocarlo (`brave-origin:16-28`). Loader no arranca nada (`glibc-loader.env:6-7`). Sin cambios en panel/launcher que afecten RSS. |
| 6 | Sin bloatware en base (glibc/GTK/Qt/systemd) | ✅ | Rutas tocadas: solo `desktop/`, `extensions/`, `docs/reports/`. `git diff`: único "systemd/GTK/Qt" es el texto que afirma **no** añadirlos (`extensions/README.md:107-108`). Dependencias Chromium de Brave quedan **documentadas** (`needed.txt`), no empaquetadas en la base. |
| 6b | Veracidad de REPORT-011 (tamaños, tests, limitaciones) | ✅ / ⚠️ | Todos los números y SHA reproducidos (§2). Declara `shellcheck` ausente (`:257-258`, `:332`) y Brave no arrancado por deps (`:318-321`); **no** explicita "sin prueba real de MangoWC/foot" (NIT-1). |
| 7 | Higiene: rutas, blobs, secretos, trailers | ✅ | `git diff --name-only main..HEAD`: 100 % dentro de `desktop/`, `extensions/`, `docs/reports/` (REPORT-007 + REPORT-011 únicamente). Sin secretos (barrido de claves/API keys: 0). Los 6 commits llevan `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING`. |

---

## 2. Reejecución — números REALES (no copiados del builder)

| Comando | Resultado medido |
|---|---|
| `CARGO_BUILD_JOBS=1 cargo test --locked` (desktop) | **15 passed, 0 failed** (6 launcher + 2 panel + 7 `tiny-ui`, incluidos los 2 nuevos de `keymap` y el de entradas). Coincide con REPORT-011:63,245. |
| `CARGO_BUILD_JOBS=1 cargo build --release --locked --target x86_64-unknown-linux-musl` | **OK**. `tiny-launcher` = **764.112 B**, `tiny-panel` = **706.768 B**; `file`: `static-pie linked, stripped`. |
| `readelf -d` / `readelf -l` de ambos binarios | **NEEDED = 0**, sin `PT_INTERP`. Sin `libwayland-client.so`, `libc.so` ni `libxkbcommon.so`. |
| `bash -n` (7 scripts) + `sh -n` (3 POSIX) | **OK** en todos. |
| `extensions/tests/negative-guards.sh` | **14 passed, 0 failed** (incluye rechazo de `--scratch /` y `/etc` en las dos recetas nuevas). |
| `extensions/tests/glibc-loader-smoke.sh <sqfs>` (Docker `alpine:3.22`) | **`GLIBC-IN-MUSL-OK`**; wrapper de la propia imagen resuelve `/ext` y ejecuta el probe. Base del contenedor sigue musl. |
| Artefactos glibc | sqfs **2.592.768 B**, SHA `222a9ecd…96d6b2f` (idéntico a REPORT-011:154-155). Loader dentro del sqfs = **215.000 B** (`unsquashfs -ll` en contenedor), `libc.so.6` = 1.926.232 B. |
| Artefactos Brave | zip **201.009.852 B**, SHA `b7548bab…31941e` (coincide con `manifest.env:11` y con el `.sha256` upstream `edcb764f…292ba226`, que lista el mismo digest); binario **321.711.424 B**; sqfs **167.346.176 B**, SHA `74398f67…0d16f85` (REPORT-011:222-224,298). |
| Recorte Brave | Stage inspeccionado: exactamente 4 `.pak` (`en-GB`, `en-US`, `es-419`, `es`), `upstream-1-LICENSE` (MPL-2.0) copiado, `needed.txt` con 32 entradas. |
| Blobs / secretos / rutas | 0 blobs >1 MB en `HEAD`; 0 archivos binarios en el diff; 0 secretos; 0 cambios fuera de los dominios permitidos. |

---

## 3. Hallazgos por severidad

### Bloqueantes — NINGUNO
No se da ninguna de las condiciones de bloqueo definidas en `AGENTS.md §3`:
no hay violación GPL-3.0-or-later (Brave/glibc agregados como componentes
separados, sin relicenciar ni enlazar), el build musl compila limpio y sin
`NEEDED`, no hay cambio que pueda provocar fallo de arranque QEMU/ISO (no se
tocaron `kernel/`, `iso-builder/` ni `core-rs/`), y no hay exceso grave de RAM
(0 procesos nuevos en reposo). Tampoco se commiteó blob grande ni la extensión
contamina la base con glibc.

### NITs (no frenan el merge)

- **NIT-1 —Documentación—** `docs/reports/REPORT-011-tui-desktop-and-brave.md:316-332`
  enumera limitaciones pero no declara explícitamente que **no se ejecutó prueba
  de humo real de MangoWC/foot** (sí está en `REPORT-007-wayland-desktop.md:400`,
  R7). Sugerencia: añadir una línea en §8.
- **NIT-2 —Funcionalidad declarada—** Brave **no arranca** en una base mínima:
  el loader solo cubre ~7 de las 32 entradas `NEEDED` (`needed.txt`: faltan
  `libnss3`, `libcups`, `libatk-*`, `libgbm`, `libpango`, etc.). Está honestamente
  documentado en `REPORT-011:200-208,318-321`; se encola como trabajo futuro, no
  bloquea.
- **NIT-3 —Herramienta—** `shellcheck` no disponible en el host
  (`REPORT-011:257-258,332`); `bash -n`/`sh -n` sí pasan. Ejecutar en CI con
  shellcheck cuando exista.
- **NIT-4 —RAM condicionada—** El modo `ephemeral` crea el perfil con
  `mktemp -d "${TMPDIR:-/run}/..."` (`brave-origin:74-76`), es decir en tmpfs
  por defecto. Es opt-in y se borra al salir; la caché HTTP **sí** está forzada a
  disco y verificada por `fstype` (`:65-93`). Conviene documentar que el perfil
  efímero consume RAM mientras la sesión está abierta (el idle sigue siendo 0).
- **NIT-5 —Defensa en profundidad—** `glibc-exec:36` y `brave-origin:107`
  anexan el `LD_LIBRARY_PATH` del llamador al `--library-path` del loader. Está
  acotado al hijo glibc y no afecta a binarios musl ni al loader del sistema;
  se podría reforzar ignorando esa variable en entornos de imagen inmutable.

---

## 4. Veredicto

**APPROVED-WITH-NITS.** Rama apta para fusión en `integration`. Las cinco
comprobaciones duras (GPLv3, compilación musl, arranque, RAM, ausencia de
blobs/contaminación) están limpias y todos los números declarados por el builder
fueron reproducidos de forma independiente. Los cinco NITs son mejoras menores
o limitaciones ya declaradas; ninguno detiene el avance.

Agent-Role: reviewer
Agent-Model: hy4
Review-Status: APPROVED-WITH-NITS
