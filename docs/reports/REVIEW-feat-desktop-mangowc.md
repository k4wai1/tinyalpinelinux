<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW-feat-desktop-mangowc — Auditoría Sprint 2 / Dominio C

- **Rama:** `feat/desktop-mangowc`
- **Base:** `main` @ `f0c42a4` (`git merge-base main HEAD` = `f0c42a40e56728d2ef182a916e3b4ee8449df87f`)
- **Commits auditados:** `77f320c` (feat desktop), `a9c0685` (REPORT-007)
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-12
- **Veredicto:** **BLOCKED** — conflicto GPLv2-only / GPL-3.0-or-later por el compositor MangoWC.

---

## 1. Checklist de auditoría

| # | Ítem | Resultado | Evidencia |
|---|---|---|---|
| 1 | SPDX `GPL-3.0-or-later` en todo archivo nuevo | **Parcial** | 28 de 29 archivos nuevos llevan cabecera. `desktop/Cargo.lock:1-3` es autogenerado por Cargo y no la lleva; `docs/reports/REPORT-007-wayland-desktop.md:360` afirma «Cabeceras SPDX en todos los archivos nuevos: OK», afirmación imprecisa. |
| 2 | Sin bloatware (GTK/Qt/Electron/glibc/systemd; Wayland puro) | **OK** (clientes Rust) | `desktop/Cargo.toml:14-18` (solo `libc`, `memmap2`, `font8x8`, `wayland-client`, `wayland-protocols-wlr`); `desktop/tiny-ui/src/lib.rs:4-8`; `desktop/tiny-ui/src/font.rs:4-6`; binarios `static-pie` sin `NEEDED` (§4). El compositor upstream C es obligatorio por el Sprint; su build arrastra `pango-dev`/`cairo-dev` (`desktop/mangowc/README.md:18`), pero no se usa GTK/Qt/Electron en el código propio. |
| 3 | RAM ≤ 45 MB en reposo | **No verificado empíricamente / verosímil** | Desglose `docs/reports/REPORT-007-wayland-desktop.md:276-290` (22–36 MB sin launcher). Cálculo correcto: 760×440×4 = 1.337 MB (`desktop/tiny-launcher/src/main.rs:61-64`) y 1024×32×4 = 128 KB (`desktop/tiny-panel/src/config.rs:36`, `desktop/tiny-panel/src/main.rs:132`, `:126`). Sin prueba de humo con compositor real (REPORT-007:394 R2, :399 R7); el RSS real de MangoWC+scenefx+Pango/Cairo en llvmpipe puede superar 45 MB. No es bloqueante por sí solo (AGENTS.md:49 exige «exceso grave de RAM»), pero debe medirse antes de distribuir. |
| 4 | Veracidad del informe | **Mayormente veraz, 2 imprecisiones** | Verificados de forma independiente: 12 tests (`REPORT-007:361-362`; `grep '#[test]'` = 12: 5 UI, 5 launcher, 2 panel), tamaños 764.112 B / 706.768 B (`REPORT-007:364-367`; §4), `static-pie`/stripped/sin NEEDED, `rustc 1.85.0`, `wayland-protocols 0.32.12` (`REPORT-007:318-319`; `desktop/Cargo.lock:195-196`). Impreciso: `REPORT-007:224` afirma `layer_rule` en `config.conf`, pero no existe tal directiva en `desktop/mangowc/config.conf:1-153`; `REPORT-007:360` (SPDX en todos, ver #1). La compatibilidad del formato `config.conf` con la versión real de MangoWC no está validada y el propio R7 lo reconoce. |
| 5 | Sin binarios > 1 MB commiteados | **OK** | `git ls-tree -r -l HEAD`: ningún blob ≥ 1 MB; `git ls-tree -r HEAD`: ningún `.so/.a/.o/.png/.sqfs/.iso`. `desktop/.gitignore:2` excluye `target/`. Artefactos reales solo en caché externa (`/home/usb/.cache/tinyalpine-rust/...`), no en el repo. |
| 6 | Sin secretos | **OK** | Escaneo de patrones de claves/tokens contraseñas: sin hallazgos (únicos matches son identificadores `token` del parser en `desktop/tiny-launcher/src/desktop.rs:185-233`). |
| 7 | Rutas solo `desktop/` + `docs/reports/REPORT-007` | **OK** | `git diff --name-status main..HEAD`: 28 archivos en `desktop/**` + 1 en `docs/reports/`; ningún toque a `assets/`, `core-rs/`, `kernel/`, `extensions/`, `iso-builder/`, `AGENTS.md` ni `README.md`. |
| 8 | Trailers builder/deepseek/PENDING | **OK** | `git log --format=full main..HEAD`: ambos commits con `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING`; `REPORT-007:6-8` coherente. `git diff --check main..HEAD` detecta solo un espacio en blanco final (`desktop/tiny-launcher/src/main.rs:697`). |
| 9 | Calidad estática tiny-ui / launcher / panel | **Nits (ver §3)** | Revisados `shm.rs`, `canvas.rs`, `font.rs`, `keymap.rs`, `logo.rs`, `desktop.rs`, `fuzzy.rs`, ambos `main.rs`, `config.rs` y los tres scripts. Sin `unsafe` sin justificar (SAFETY en `desktop/tiny-ui/src/shm.rs:72-74`, `:102-107`; `desktop/tiny-panel/src/main.rs:372` usa `libc::geteuid()` innecesariamente `unsafe`). `sh -n` de scripts: reportado OK (`REPORT-007:358-359`); no se reproducen errores de sintaxis en la lectura. |

---

## 2. Dictamen de licencia (crítico) — **BLOQUEANTE**

### 2.1 Hechos verificados

1. **Los archivos del repo no copian código de MangoWC.** La configuración propia lleva SPDX GPL-3.0-or-later (`desktop/mangowc/config.conf:1`) y los clientes son código propio (`desktop/tiny-*/src/*.rs:1`). Hasta aquí, no hay incorporación de código GPLv3 *en el árbol*.
2. **Pero el entregable depende de MangoWC como compositor obligatorio**, no es una sugerencia opcional:
   - `desktop/session.sh:22,23,52-55,109-110`: exige `mango`, busca su config y lo ejecuta (`"$MANGO_BIN" -c "$MANGO_CONFIG" &`).
   - `desktop/mangowc/README.md:29,32`: instruye `git clone ... mangowm/mango.git` e `install -Dm755 build/mango /usr/bin/mango`.
   - `docs/reports/REPORT-007-wayland-desktop.md:20-22,210-237`: el diseño entero se define alrededor de MangoWC.
   - `AGENTS.md:10,13` define el compositor MangoWC como parte de la **base** del sistema («Base completa (Kernel + Initramfs + MangoWC + Lanzador + Daemons base) ≤ 130 MB»).
3. **Licencia upstream confirmada:** el `LICENSE` de `github.com/mangowm/mango` (clonado en `desktop/mangowc/README.md:29`) dice: *«either version 3 of the License, or (at your option) any later version»* y contiene el texto íntegro de GPLv3; el badge del README upstream es `GPL-3.0`. Es **GPL-3.0-or-later**, no GPL-2.0-or-later. (Fuente: `https://raw.githubusercontent.com/mangowm/mango/main/LICENSE` y `.../README.md`, consultados en esta auditoría.)
4. **El plan de imagen/ISO empaquetaría ese binario GPLv3** dentro del sistema, junto a la base GPL-3.0-or-later: `desktop/mangowc/README.md:37` lo instala en `/usr/bin/mango` y `session.sh:109` lo arranca como sesión; `REPORT-007:417` deja «decidir la licencia del compositor (R1) antes de construir la ISO», es decir, reconocen que ISO incluiría MangoWC.

### 2.2 Conflicto

- GPL-3.0-or-later **no** autoriza relicenciar a GPLv3. GPL-3.0 **no** autoriza distribuir bajo GPLv2. La cláusula «or later» de MangoWC no salva la combinación: permite GPLv3+, nunca GPLv2, y TinyAlpine declara explícitamente `GPL-3.0-or-later` (`desktop/Cargo.toml:9`, cabeceras SPDX, `AGENTS.md:4,7`).
- Los clientes y el compositor no son «bibliotecas enlazadas», pero **no son meros programas independientes cualquiera**: AGENTS.md define a MangoWC como parte integral de la base y el stack se diseña exclusivamente para él (binds, layer-shell, arranque). Aun aceptando la excepción de agregación de GPLv3 §5 para una ISO, el proyecto tiene una **regla dura** que va más allá del derecho de autor: `AGENTS.md:7` —«Prohibido incorporar dependencias incompatibles con GPLv2»— y `AGENTS.md:4` —«bajo licencia GPLv2»—. Incorporar MangoWC como dependencia de ejecución obligatoria del sistema viola esa restricción.
- El builder documentó el riesgo (`REPORT-007:393` R1, `desktop/mangowc/README.md:107-115`) pero lo degradó a «revisión legal futura» mientras ya implementa, commitea y documenta el empaquetado completo. No hay mitigación aplicada: el compositor sigue siendo GPLv3 y es el único soportado.
- Consecuencia: **violación de la restricción 1 de AGENTS.md**. Según `AGENTS.md:49`, «violación GPLv2» es disparador de `BLOCKED`; por tanto esta rama **no debe fusionarse en `integration`/`main` ni incluirse en la ISO** tal cual.

### 2.3 Opciones (decisión del Orchestrador; `AGENTS.md:22` reserva AGENTS.md/LICENSE a main)

1. **Sustituir el compositor** por uno con licencia compatible (MIT/BSD o GPL-2.0-or-later; p. ej. sway, labwc, river, cage u otro wlroots-compositor), rehaciendo `config.conf`, binds y `session.sh`. Requiere además enmendar `AGENTS.md:10,13,28` donde MangoWC es requisito del Sprint.
2. **Relicenciar el proyecto** a GPL-3.0 (o GPL-2.0-or-later donde proceda): cambiar `LICENSE` (que además no existe en la raíz de este worktree), `AGENTS.md:4,7`, todos los SPDX y el manifiesto `desktop/Cargo.toml:9`. Decisión del Orchestrador; rompe la identidad «GPLv2» del proyecto.
3. **Separar MangoWC como paquete externo/agregado** con licencia GPLv3 explícita, oferta de fuente y límites claros frente a la base GPL-3.0-or-later, sin instalarlo como parte del «sistema base». Incluso así la restricción 1 redactada prohíbe la dependencia incompatible: exigiría una excepción formal del Orchestrador. Los clientes quedarían acoplados a un compositor GPLv3.
4. **Conservar solo los clientes Rust** (`tiny-ui`, `tiny-launcher`, `tiny-panel`, LICENSE-neutrales para el compositor) y diferir la elección del compositor a una decisión formal antes del empaquetado ISO.

**Recomendación del revisor:** opción 1 o 4; en cualquier caso, decisión del Orchestrador documentada **antes** de cualquier merge o construcción de ISO.

---

## 3. Hallazgos por severidad

### Bloqueante
- **L-1 (GPLv2, BLOCKED).** Distribución conjunta planificada de MangoWC GPL-3.0-or-later con la base GPL-3.0-or-later. Evidencia: §2.1; `AGENTS.md:7,49`; `desktop/mangowc/README.md:29,32,37,109-115`; `desktop/session.sh:22,52-55,109`; `REPORT-007:393,417`.

### Medios (no bloquean el merge según AGENTS.md:49, pero corrigibles en la rama)
- **M-1 — Caps Lock mal detectado.** `desktop/tiny-ui/src/keymap.rs:50` calcula `self.caps = locked & Self::SHIFT != 0`, usando el bit 0 (Shift) del mask `mods_locked`. En Wayland/XKB el bit de **Lock (Caps Lock) es el 1**, valor `1 << 1 = 2` (`SHIFT=1`, `CONTROL=4`, `ALT=8` en `:40-42`). Consecuencia: Caps Lock no funciona y un Shift bloqueado activa mayúsculas. `Modifiers::apply` además ignora `mods_latched`. Los tests (`:157-179`) pasan `caps` directamente a `translate()` y no ejercitan `apply()`, por lo que no lo detectan. Sugerencia: constante `LOCK: u32 = 1 << 1` y `self.caps = locked & Self::LOCK != 0` (+ test de `apply`).
- **M-2 — Veracidad parcial del informe.** `REPORT-007:224` describe `layer_rule` para panel/launcher; `desktop/mangowc/config.conf:1-153` no contiene ninguna `layer_rule`. Debe eliminarse la afirmación o añadirse la directiva real (sujeto a la decisión de licencia de §2).

### Nits / observaciones menores
- **N-1 — SPDX de `Cargo.lock`.** `desktop/Cargo.lock:1-3` sin cabecera (autogenerado; no debe editarse a mano). Ajustar la afirmación de `REPORT-007:360` a «todos los archivos editables nuevos».
- **N-2 — Churn de buffers.** `desktop/tiny-launcher/src/main.rs:311-324` y `desktop/tiny-panel/src/main.rs:185-198` crean un `memfd`+`mmap` nuevo por frame y solo lo liberan al recibir `wl_buffer.release` (`:534-546`, `:489-502`); si el compositor no libera, `Vec<ShmBuffer>` crece sin límite. Documentado como R10 (`REPORT-007:402`), pero merece techo o reutilización de pool.
- **N-3 — Fallos silenciosos de render.** Si `shm::create` falla, `draw()` retorna sin mostrar estado (`main.rs:312-314` launcher, `:186-188` panel). Considerar `set_status`/log.
- **N-4 — `wl_shm` sin sellos.** `desktop/tiny-ui/src/shm.rs:104` usa `MFD_CLOEXEC` pero no `MFD_ALLOW_SEALING`/`F_SEAL_*`; no es explotable en este diseño (fd privado), pero `F_SEAL_SHRINK/GROW` haría el buffer inmutable frente a reescrituras accidentales.
- **N-5 — Cast sin comprobación.** `desktop/tiny-ui/src/shm.rs:76` pasa `size as i32` a `create_pool`; los tamaños actuales (≤ 4096×2048×4) no desbordan, pero conviene `i32::try_from(size)`.
- **N-6 — Temp previsible.** `desktop/tiny-panel/src/config.rs:145-147` usa `with_extension("tmp.<pid>")` + `fs::write` sin `O_EXCL` ni `fsync`; en `/etc` root-only, riesgo bajo; `O_CREAT|O_EXCL` + sync sería más robusto.
- **N-7 — `TryExec` sin bit ejecutable.** `desktop/tiny-launcher/src/desktop.rs:242-249` comprueba `is_file()` pero no permisos de ejecución; la entrada puede listarse y fallar al lanzar.
- **N-8 — `unsafe` innecesario.** `desktop/tiny-panel/src/main.rs:372` envuelve `libc::geteuid()` en `unsafe` (la función es segura en `libc`); limpiar.
- **N-9 — LTO fuera de `RUSTFLAGS`.** `desktop/.cargo/config.toml:4-8` no incluye `-C lto=yes` como exige `AGENTS.md:8`; está en `[profile.release] lto = true` (`desktop/Cargo.toml:16-20`), equivalente para release y justificado en `REPORT-007:350-352`. Aceptable; documentar la equivalencia.
- **N-10 — Espacio final.** `git diff --check` detecta línea en blanco al final de `desktop/tiny-launcher/src/main.rs:697`.
- **N-11 — Sin prueba de humo / medición real.** El mismo builder lo registra en R2/R7 (`REPORT-007:394,399`) y en §12. Requiere sesión MangoWC real y `VmRSS` antes de certificar el presupuesto de RAM y la sintaxis real de `config.conf`.

---

## 4. Reproducción de compilación y artefactos (verificación del revisor)

- `git merge-base main HEAD` = `f0c42a4...` ✔; `git log main..HEAD` = 2 commits con trailers correctos ✔.
- Toolchain local del builder ubicada en `/home/usb/.cache/tinyalpine-rust/prefix-gnu/bin` → `rustc 1.85.0` ✔ (no en `PATH` del revisor; no se recompiló, pero los artefactos están disponibles).
- `file` sobre los binarios del release musl:
  - `tiny-launcher`: **764112 bytes**, `ELF ... static-pie linked, stripped` ✔ (coincide con `REPORT-007:364`).
  - `tiny-panel`: **706768 bytes**, `ELF ... static-pie linked, stripped` ✔ (coincide con `REPORT-007:364`).
  - `readelf -d`: solo `FLAGS`/`FLAGS_1` (`BIND_NOW`, `NOW PIE`); **sin entradas NEEDED** ✔ (coincide con `REPORT-007:365-367`).
  - Ambos `--help` responden ✔.
- `wayland-protocols` fijado en `0.32.12` (`desktop/Cargo.lock:195-196`) ✔; 12 `#[test]` ✔; `git fsck` sin errores ✔; `git status --short` limpio antes de esta revisión ✔.

---

## 5. Veredicto

**BLOCKED.** La implementación de los clientes Rust es sólida y la compilación/tests/tamaños son verificables y coinciden con el informe, pero la rama hace de MangoWC (GPL-3.0-or-later) el compositor obligatorio del sistema base GPL-3.0-or-later y su documentación instruye compilarlo e instalarlo en la imagen. Esto viola la restricción 1 de `AGENTS.md:7` y activa el criterio de bloqueo de `AGENTS.md:49`.

Acción requerida: el Orchestrador decide la vía (§2.3) y el builder corrige sobre la misma rama. **No fusionar en `integration`/`main`; no empaquetar en ISO** hasta que el conflicto de licencia esté resuelto. Los hallazgos M-1, M-2 y N-1..N-11 pueden atenderse en el mismo ciclo, pero no alteran el veredicto.
