<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW-feat-desktop-mangowc — Reauditoría tras la migración de licencia

- **Rama:** `feat/desktop-mangowc`
- **Base actual:** `main` @ `484fe02` (`LICENSE` GPLv3 oficial + `AGENTS.md`/agentes/SPDX del árbol)
- **Commits auditados:** `77f320c`, `a9c0685`, `9c0f118` (review BLOCKED previo), `10b3723` (merge de `main`), `cad92e2` (relicense propio)
- **Veredicto anterior:** BLOCKED (conflicto GPLv2-only / MangoWC GPL-3.0)
- **Veredicto actual:** **APPROVED-WITH-NITS** — el conflicto de licencia está resuelto; quedan nits no bloqueantes.
- **Rol:** reviewer (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Fecha:** 2026-12-13

---

## 1. Cambios de licencia auditados

| Elemento | Estado | Evidencia |
|---|---|---|
| `LICENSE` raíz GPLv3 oficial | **OK** | `LICENSE:1-3` «GNU GENERAL PUBLIC LICENSE / Version 3, 29 June 2007»; añadido en `main` por `484fe02`. |
| `AGENTS.md` actualizado | **OK** | `AGENTS.md:4` «bajo licencia **GPL-3.0-or-later**»; `:7` exige SPDX `GPL-3.0-or-later` y prohíbe dependencias incompatibles; `:39`, `:49` actualizan criterios del revisor y del BLOCKED. |
| MangoWC ratificado como compositor oficial | **OK** | `AGENTS.md:13` «para **MangoWC**, compositor Wayland oficial del proyecto»; `AGENTS.md:10,28` lo mantienen en la base y en el Dominio C. |
| Agentes OpenCode actualizados | **OK** | `.opencode/agents/builder.md:2,17`, `.opencode/agents/reviewer.md:2,24,31` referencian `GPL-3.0-or-later`. |
| Merge y relicense de la rama | **OK** | `10b3723` (padres `9c0f118` + `484fe02`); `cad92e2` con trailers `Agent-Role: orchestrator`, `Agent-Model: deepseek`, `Review-Status: APPROVED`. |

---

## 2. Checklist de la nueva regla GPL-3.0-or-later

| # | Ítem | Resultado | Evidencia |
|---|---|---|---|
| 1 | SPDX `GPL-3.0-or-later` en todos los archivos nuevos de la rama (incluidos los creados antes del cambio) | **OK (29/30)** | Los 30 archivos añadidos en `desktop/**` y `docs/reports/` llevan cabecera `GPL-3.0-or-later`, excepto `desktop/Cargo.lock:1-3` (autogenerado por Cargo, «not intended for manual editing»). `git grep 'GPL-2.0'` sobre el árbol tracked: **0 resultados**. Recuento de SPDX en `desktop/`, `docs/reports/`, `AGENTS.md`, `.opencode/`: 52 occurrences, todas `GPL-3.0-or-later`. |
| 2 | `license = "GPL-3.0-or-later"` en los Cargo.toml de `desktop/` | **OK** | `desktop/Cargo.toml:9` (workspace) y `:1` SPDX; los tres crates usan `license.workspace = true` (`desktop/tiny-ui/Cargo.toml:7`, `desktop/tiny-launcher/Cargo.toml:7`, `desktop/tiny-panel/Cargo.toml:7`), que resuelve a `GPL-3.0-or-later`. |
| 3 | Cabecera SPDX en el contenido generado en runtime | **OK** | `desktop/tiny-panel/src/config.rs:130` escribe `# SPDX-License-Identifier: GPL-3.0-or-later` en el `extensions.conf` que genera el panel. |
| 4 | Dependencias compatibles con GPLv3 | **OK** | Crates del lock (`bitflags`, `cc`, `downcast-rs`, `errno`, `find-msvc-tools`, `font8x8`, `libc`, `linux-raw-sys`, `memchr`, `memmap2`, `pkg-config`, `proc-macro2`, `quick-xml`, `quote`, `rustix`, `shlex`, `smallvec`, `unicode-ident`, `wayland-backend`, `wayland-client`, `wayland-protocols`, `wayland-protocols-wlr`, `wayland-scanner`, `wayland-sys`, `windows-link`, `windows-sys`): MIT / MIT OR Apache-2.0 / MIT OR Apache-2.0 WITH LLVM-exception — todos compatibles con GPL-3.0-or-later. No hay GPLv2-only, AGPL, MPL ni dependencias no libres. (`Cargo.lock` no almacena campos `license`; los hornarios se declaran en `desktop/README.md:50-60` y `REPORT-007:306-320`.) |
| 5 | Coherencia documental: sin afirmaciones de incompatibilidad de MangoWC | **OK con 2 nits** | `REPORT-007:320` «MangoWC upstream es GPL-3.0-or-later, compatible con la licencia del proyecto»; `REPORT-007:393` R1 marcado **Resuelto**; `desktop/mangowc/README.md:107-113` sección «Licencia» reescrita como compatible. Nits: `REPORT-007:417` aún dice «Decidir la licencia del compositor (R1) antes de construir la ISO» (paso obsoleto); `desktop/tiny-ui/src/font.rs:4` dice «MIT licensed (GPLv2-compatible)» (terminología antigua, aunque técnicamente MIT sigue siendo compatible). |
| 6 | Sin regresiones funcionales por el relicense | **OK** | `git diff 9c0f118 HEAD -- desktop` (excluyendo líneas SPDX) solo cambia metadatos/prosa: `license =`, el texto de `desktop/README.md`, y la sección de licencia de `desktop/mangowc/README.md`; el único cambio en código es la cadena SPDX escrita por `config.rs:130`. No hay cambios lógicos. |
| 7 | Sin bloatware (GTK/Qt/Electron/glibc/systemd; Wayland puro) | **OK** | `desktop/Cargo.toml:14-18`, `desktop/tiny-ui/src/lib.rs:4-8`, `desktop/tiny-ui/src/font.rs:5-6`; binarios `static-pie` sin `NEEDED` (§4). El compositor C upstream es el oficial ratificado, no toolkit de UI propio. |
| 8 | RAM ≤ 45 MB estimada | **OK (estimación, sin medición real)** | `REPORT-007:276-290`: 22–36 MB en reposo; buffers 760×440×4 = 1.337 MB (`tiny-launcher/src/main.rs:61-64`) y 1024×32×4 = 128 KB (`tiny-panel/src/config.rs:36`, `main.rs:126,132`). Sin prueba de humo (R2/R7 en `REPORT-007:394,399`); no hay indicios de exceso grave, así que no dispara BLOCKED (`AGENTS.md:49`). |
| 9 | Binarios no commiteados / sin secretos / scope | **OK** | `git ls-tree -r -l HEAD`: ningún blob ≥ 1 MB ni extensiones binarias; `desktop/.gitignore:2` excluye `target/`. Escaneo de secretos sin hallazgos. `git diff --name-status main...HEAD`: 29 archivos en `desktop/**` + 1 en `docs/reports/`; sin toques a `assets/`, `core-rs/`, `kernel/`, `extensions/`, `iso-builder/`, `AGENTS.md` ni `README.md`. |
| 10 | Trailers de commits | **OK** | `git log --format=full main..HEAD`: `10b3723` y `cad92e2` con `Agent-Role: orchestrator`, `Agent-Model: deepseek`, `Review-Status: APPROVED`; commits originales con `builder/deepseek/PENDING`. `git status --short` limpio. |

---

## 3. Dictamen de licencia (resuelto)

El bloqueo anterior se originaba en la combinación de MangoWC **GPL-3.0-or-later** con una base **GPL-2.0-only**, que violaba la entonces restricción 1 de `AGENTS.md`. La decisión del Orchestrador (`484fe02` en `main`, ratificada en la rama mediante `10b3723` + `cad92e2`) migró todo el proyecto a **GPL-3.0-or-later**:

- `LICENSE:1-3` contiene el texto oficial de GPLv3.
- `AGENTS.md:4,7` y `.opencode/agents/*` usan la nueva licencia; `AGENTS.md:13` nombra a MangoWC como compositor oficial.
- MangoWC es GPL-3.0-or-later (verificado en `https://raw.githubusercontent.com/mangowm/mango/main/LICENSE`) → **ahora compatible** con la licencia del proyecto; las dependencias MIT/Apache-2.0 también lo son.
- No se copia código de MangoWC al repositorio (`desktop/mangowc/README.md:112-113`); solo configuración propia SPDX GPL-3.0-or-later (`desktop/mangowc/config.conf:1`).

**Conclusión:** no existe ya violación de licencia. El criterio de BLOCKED por licencia de `AGENTS.md:49` no se cumple.

---

## 4. Revalidación de hallazgos no-licencia del review anterior

| ID | Hallazgo previo | ¿Sigue? | Severidad actual |
|---|---|---|---|
| M-1 | Caps Lock detectado con el bit de Shift: `desktop/tiny-ui/src/keymap.rs:50` `self.caps = locked & Self::SHIFT != 0`; en XKB/Wayland Lock es bit 1 (`1<<1`), no bit 0. `Modifiers::apply` ignora `mods_latched`; los tests (`:157-179`) pasan `caps` directo a `translate()` y no cubren `apply()`. | **Sí, sin cambios** | **Medio (nit funcional)** — no bloquea merge; corregir en tarea futura con `const LOCK: u32 = 1 << 1` y test de `apply()`. |
| M-2 | `REPORT-007:224` afirma `layer_rule` en `config.conf`; `grep -c layer_rule desktop/mangowc/config.conf` = 0. | **Sí** | **Medio (nit documental)** — quitar la afirmación o añadir la directiva real. |
| N-1 | `desktop/Cargo.lock:1-3` sin SPDX (autogenerado) frente a la afirmación «SPDX en todos los archivos nuevos». | **Sí** | **Nit** — ajustar `REPORT-007:360`; no editar el lock a mano. |
| N-2 | Churn de buffers `wl_shm`: `main.rs:311-324` (launcher) y `:185-198` (panel) crean un buffer por frame y lo retienen hasta `release` (`:534-546`, `:489-502`). | **Sí** | **Nit** — documentado como R10 (`REPORT-007:402`). |
| N-3 | Fallos silenciosos de `shm::create` en `draw()` (`launcher main.rs:312-314`, `panel main.rs:186-188`). | **Sí** | **Nit**. |
| N-4 | `shm.rs:104` `MFD_CLOEXEC` sin `MFD_ALLOW_SEALING`/`F_SEAL_*`. | **Sí** | **Nit**. |
| N-5 | `shm.rs:76` `size as i32` sin `try_from` (tamaños actuales ≤ 4096×2048×4 no desbordan). | **Sí** | **Nit**. |
| N-6 | `config.rs:145-147` temp `tmp.<pid>` con `fs::write`, sin `O_EXCL`/`fsync`. | **Sí** | **Nit**. |
| N-7 | `desktop.rs:242-249` `TryExec` comprueba `is_file()` pero no bit ejecutable. | **Sí** | **Nit**. |
| N-8 | `panel/main.rs:372` `unsafe` innecesario alrededor de `libc::geteuid()`. | **Sí** | **Nit**. |
| N-9 | LTO en `[profile.release]` (`desktop/Cargo.toml:16-20`) en vez de `RUSTFLAGS -C lto=yes` (`AGENTS.md:8`); equivalente para release, justificado en `REPORT-007:350-352`. | **Sí (aceptado)** | **Nit / documentar equivalencia**. |
| N-10 | `git diff --check`: línea en blanco al final de `desktop/tiny-launcher/src/main.rs:697`. | **Sí** | **Nit trivial**. |
| N-11 | Sin prueba de humo con compositor real ni medición de `VmRSS` (R2/R7). | **Sí** | **Nit / condición para certificar RAM**; no bloquea. |
| N-12 (nuevo) | `REPORT-007:417` paso obsoleto «Decidir la licencia del compositor (R1) antes de construir la ISO» pese a R1 resuelto en `:393`. | **Nuevo** | **Nit documental**. |
| N-13 (nuevo) | `desktop/tiny-ui/src/font.rs:4` «MIT licensed (GPLv2-compatible)»: MIT sigue siendo compatible con GPLv3, pero la redacción es heredada del régimen anterior. | **Nuevo** | **Nit documental**. |

Ninguno de estos hallazgos activa los criterios de BLOCKED de `AGENTS.md:49` (violación GPLv3, fallo de compilación musl, panic/fallo de arranque en QEMU o exceso grave de RAM).

---

## 5. Verificación de compilación y artefactos

- Toolchain local del builder: `/home/usb/.cache/tinyalpine-rust/prefix-gnu/bin/rustc` → `rustc 1.85.0`; artefactos de release musl presentes en `/home/usb/.cache/tinyalpine-rust/target/x86_64-unknown-linux-musl/release/`.
- `tiny-launcher`: **764112 bytes**, `ELF ... static-pie linked, stripped`, **0 entradas `NEEDED`**, `--help` OK.
- `tiny-panel`: **706768 bytes**, `ELF ... static-pie linked, stripped`, **0 entradas `NEEDED`**, `--help` OK.
- Coinciden exactamente con `REPORT-007:361-367` (12/12 tests: 5 UI, 5 launcher, 2 panel — `grep '#[test]'` = 12). `wayland-protocols` 0.32.12 fijado (`desktop/Cargo.lock:195-196`).
- El revisor **no recompiló**: el único cambio de código desde el review anterior es una cadena SPDX, y el resto son metadatos/prosa (§2.6); por tanto el estado de compilación musl verificado sigue vigente. No se detecta cambio que pueda romper el build.

---

## 6. Veredicto y recomendación de merge

**APPROVED-WITH-NITS.** Rama apta para que el Orchestrador la fusione en `integration`: MangoWC es compatible bajo GPL-3.0-or-later, la documentación ya no sostiene la incompatibilidad, las dependencias son compatibles, el build musl está verificado, el scope es correcto y no hay bloatware, secretos ni binarios commiteados.

Los hallazgos M-1, M-2 y N-1..N-13 se encolan como mejoras menores (sin frenar el avance). Antes de construir la ISO conviene: ejecutar la prueba de humo con MangoWC real, medir `VmRSS` y validar `config.conf` contra la versión empaquetada (`REPORT-007:411-416`).
