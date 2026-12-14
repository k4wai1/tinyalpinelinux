<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/sprint6-unified-iso` (Sprint 6)

- **Rama / base:** `feat/sprint6-unified-iso` sobre `f8ceaad` (Sprint 5).
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-sprint6-unified-iso`.
- **Commits auditados:** `3b1f0ae`, `ce86521`, `f930ef5`, `03b6d57`, `ef97e08`.
- **Rol / modelo:** reviewer, `opunl/hy4-flash-free`.
- **Fecha:** 2026-12-14.
- **Veredicto:** **APPROVED-WITH-NITS** (apto para merge; NITs no bloqueantes).

No se reejecutó QEMU: el host tenía ~752 MB disponibles y la evidencia
versionada fuera del repo es coherente y suficiente (se inspeccionó
directamente). No se modificó código ni informes del builder.

---

## 1. Checklist de auditoría (evidencia `archivo:línea`)

| # | Comprobación | Resultado | Evidencia |
|---|---|---|---|
| 1 | Los 5 commits traen `Agent-Role: builder`, `Agent-Model: deepseek`, `Review-Status: PENDING` | OK | `git log --format=full f8ceaad..HEAD` sobre el worktree |
| 1 | Diff = 11 archivos, +619/−16; sin binarios >1 MB en git, sin secretos | OK | `git diff --stat/numstat`, `git ls-tree -r -l HEAD`, escaneo del diff |
| 1 | Árbol limpio; solo `core-rs/src`, `docs/reports`, `scripts/sprint4-boot` | OK | `git status --short` (vacío); `git diff --name-only` |
| 2 | BIOS arranca de ISO con `-cdrom -boot d`, sin `-kernel` | OK | `scripts/sprint4-boot/run-iso-bios-512mb.sh:27-28`; El Torito `xorriso`: img BIOS `/isolinux/isolinux.bin` + img UEFI `/boot/efi.img` |
| 2 | BIOS log: medio montado, init Rust, zram zstd, root+glibc overlay, switch root, stage2, marcadores, poweroff sin panic | OK | `tmp/sprint6/evidence/bios-serial.log:1,3-8,15-18,33,82,101,102` (`reboot: Power down`, sin `Kernel panic`/`BUG:`) |
| 2 | UEFI log: OVMF `BdsDxe` + `UEFI QEMU DVD-ROM`, GRUB `TinyAlpine`, mismos marcadores, sin panic | OK | `tmp/sprint6/evidence/uefi-serial.log:1-2,7-9,23-26,90,108-110` |
| 2 | Escritorio: udev/input `event0..event4` grupo `input`, DRM `card0`/`renderD128`, seatd, mango+foot vivos, `DESKTOP_READY` | OK | `tmp/sprint6/evidence/tb-serial-a.log:104-113,118,147-155,160`; sin `udevd not found` |
| 2 | Captura real 1280×800, no negra, panel `tiny-panel` + foot con texto esperado | OK | `tmp/sprint6/evidence/tb-shot-01.png` (inspeccionada: `file` → 1280×800, 9217 B; panel con `rust/docker/opencode/Apps/Persist`, foot con `TinyAlpine foot running on MangoWC`, `uname -a`, `free -m`) |
| 2 | Misma ISO en los 3 modos (sha `7d2fab41…`, 117 440 512 B) | OK | los 3 arneses usan `ISO=${ISO:-$W/iso/tinyalpine-tinyalpine.iso}` (`run-iso-bios:16`, `run-iso-uefi:18`, `run-desktop:17`); `sha256sum` = `7d2fab41723dd…`; `iso/…manifest.txt:3-4` |
| 2 | Kernel/initramfs extraídos de la ISO coinciden con los hashes declarados | OK | extracción con `xorriso -osirrox` → `4fbaf3bc…` (8 238 080 B) y `0314552f…` (1 204 408 B); `docs/reports/REPORT-014…md:191-192,203-204` |
| 2 | Tamaños/hashes de artefactos vs. REPORT-014 y manifiesto | OK | ISO, `root.sqfs` (`d70a5a07…`), glibc ext (`a7c09abf…`), `init` (`f3b67f47…`), busybox (`f4da8975…`) y los 4 módulos ATA coinciden; `manifest.txt:9-17`, `REPORT-014:188-198` |
| 3 | `root.sqfs` contiene `/sbin/udevd`, applets relativos a busybox, `mango/foot/tiny-panel`, libs pango/cairo/libEGL | OK | `unsquashfs -l` en `alpine:3.22`: `sbin/udevd`, `bin/{grep,free,poweroff,sync,sh}`, `usr/bin/{mango,foot,tiny-panel}`, `libpango-1.0.so.0`, `libcairo.so.2`, `libEGL.so.1`; `ls -l guest-root/bin/*` → `-> busybox` |
| 3 | Ensamblado falla cerrado si falta `udevd` | OK | `scripts/sprint4-boot/assemble-guest-root.sh:57-66` (`exit 1`); receta reproducible en `REPORT-014:222-245` |
| 4 | MAYOR-1: fast-path exige root compuesto; arranque normal intacto | OK | `core-rs/src/bin/init.rs:832-834,906-914,926-930`; tests `:1027-1035,1036`; BIOS/UEFI `:15-18` confirman stage1→stage2 |
| 4 | MAYOR-2: guarda rechaza symlink final/intermedio/`..`/`//`/barra final/`realpath` raro | OK | `scripts/sprint4-boot/lib-guard.sh:21-124`; 22/22 casos en `test-assemble-guard.sh` + 6 sondas adicionales del revisor, todas rechazadas |
| 4 | `tiny-persist` mantiene `openat(O_NOFOLLOW)` por componente + test nuevo | OK | `core-rs/src/bin/tiny-persist.rs:1664-1680`; test pasa; no se debilitaron comprobaciones |
| 4 | MENOR: errores `run`+`release` combinados en ambas sesiones | OK | `core-rs/src/apk/modes.rs:388-395,710-719`; test `:1121` pasa |
| 4 | MENOR: `REPORT-013` ya no afirma `/dev/sr0`; arneses exigen nuevos marcadores | OK | `docs/reports/REPORT-013…md:22-24,164-166`; `run-iso-bios:57,59`, `run-iso-uefi:67,69` |
| 5 | `cargo test` musl (`--no-fail-fast`, `jobs=1`, `crt-static`) | OK | 109 pasados / 0 fallidos: `init 11`, `tiny-apk 72`, `tiny-net 6`, `tiny-persist 15`, `tiny-sys 5`; tests nuevos OK |
| 6 | SPDX GPL-3.0-or-later en los 11 archivos tocados | OK | cabecera presente en todos (incl. `REPORT-014:1`) |
| 6 | Sin bloatware en base (glibc solo extensión; sin GTK/Qt/systemd/Electron) | OK | escaneo `unsquashfs -l` sin coincidencias; `GLIBC_IN_BASE_ABSENT_OK`/`GLIBC_ISOLATED_PROBE_OK` en BIOS/UEFI |
| 6 | RAM: sin OOM; `free -m` real | OK (con salvedad NIT-3) | BIOS `:36` (used 19/477), escritorio `:158-160` (used 79, available 344, `DESKTOP_READY`), zram zstd `:32` |
| 6 | Veracidad de REPORT-014 (hashes, extractos, captura, limitaciones honestas) | OK (con NIT-1) | hashes verificados; extractos coinciden con logs; §8 declara límites en `REPORT-014:392-411` |

---

## 2. Hallazgos por severidad

### BLOQUEANTE — ninguno
No hay violación GPLv3 (`pango`/`cairo`/`mesa` son compatibles con GPL-3.0-or-later),
ni fallo de compilación musl, ni panic/fallo de arranque real (BIOS y UEFI llegan a
stage2 y `BOOT_TEXT_OK`; escritorio llega a `DESKTOP_READY`), ni OOM demostrado.

### MAYOR — ninguno abierto
Los dos hallazgos MAYOR de Sprint 5 quedan cerrados con código + test + evidencia
de arranque: MAYOR-1 (`init.rs:832,906-914,1027`) y MAYOR-2
(`lib-guard.sh:75-124`, `test-assemble-guard.sh`, 22/22). La causa raíz del
escritorio (`/sbin/udevd` ausente y applets con path absoluto del host) está
corregida en `assemble-guest-root.sh:43-68,96-106` y confirmada en la VM.

### MENOR — ninguno abierto
El error combinado `run`+`release` y la corrección de `REPORT-013` están
verificados (tabla §1, filas 4 y 5).

### NITs (no bloquean merge)

- **NIT-1 — desglose de tests mal etiquetado en REPORT-014:129-134.** El informe
  dice `apk (lib): 72` y `tiny-apk bin: 6`; la ejecución real muestra
  `src/bin/tiny-apk.rs: 72 tests` (incluye `shared_session_reports…`) y
  `src/bin/tiny-net.rs: 6 tests`. El total (109) es correcto y todos pasan;
  conviene corregir las etiquetas y añadir la línea de `tiny-net`.
- **NIT-2 — expansión de pathname en `lib-guard.sh:84`.** `for guard_comp in
  $guard_rest` sin `set -f` podría expandir comodines si un componente contuviera
  `*`/`?`/`[`. Los llamadores usan rutas fijas y las comprobaciones de
  `realpath -e` + sistema vetado (`:102-119`) siguen fallando cerrado; reforzar
  con `set -f` sería más robusto.
- **NIT-3 — métrica de RAM ambigua.** `mango[188]: VmRSS 145564 kB`
  (`tb-serial-a.log:153`) supera el objetivo de 130 MB si se mide por RSS del
  compositor, mientras `used=79 MB` / `available=344 MB` (`:158-159`) cumplen
  el presupuesto si se mide por memoria anónima. `REPORT-014:394-400` lo declare
  honestamente como limitación de `pixman/swrast` sin GPU; sugiero explicitar
  cuál de las dos métricas es la normativa en el informe.
- **NIT-4 — BIOS: evidencia de El Torito indirecta.** `bios-serial.log` arranca
  en el mensaje de init (`:1`) y no incluye líneas de SeaBIOS/GRUB; la prueba de
  El Torito proviene del arnés (`-cdrom`, `:27-28`) y del `xorriso` del ISO.
  La UEFI sí registra `BdsDxe`/`UEFI QEMU DVD-ROM`/GRUB (`uefi-serial.log:1-7`).
  No afecta al veredicto, pero añadir las primeras líneas del serial BIOS
  reforzaría la trazabilidad.

---

## 3. Veredicto

**APPROVED-WITH-NITS.** La rama cierra los hallazgos de Sprint 5, reconstruye un
root y una ISO unificados y demuestra arranque real a 512 MB en BIOS y UEFI desde
el mismo artefacto (`7d2fab41…`), con escritorio MangoWC + foot y captura real
1280×800. `cargo test` musl y los 22 casos de la guarda pasan. Los NITs son
mejoras documentales/defensivas que no frenan el merge a `integration`.

Cadena de confianza del artefacto único: `run-iso-bios:16` / `run-iso-uefi:18` /
`run-desktop:17` → mismo ISO; el escritorio usa kernel/initramfs extraídos de esa
ISO (`4fbaf3bc…` / `0314552f…`) y la ISO como `virtio-blk` de solo lectura,
limitación declarada en `REPORT-014:405-409`: aceptable porque El Torito/GRUB ya
está cubierto por BIOS y UEFI sobre el mismo fichero.
