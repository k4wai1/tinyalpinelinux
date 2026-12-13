<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — feat/sprint5-iso-and-tui-e2e

- **Revisor:** hy4 (`Agent-Role: reviewer`, `Agent-Model: hy4`)
- **Rama:** `feat/sprint5-iso-and-tui-e2e`, base `a1f52c8`, HEAD `bceae3e`
- **Fecha:** 2026-12-13
- **Veredicto:** **APPROVED-WITH-NITS**

## 1. Checklist de auditoría

| # | Comprobación | Evidencia | Resultado |
|---|---|---|---|
| 1 | 7 commits con trailers `Agent-Role: builder` / `Agent-Model: deepseek` / `Review-Status: PENDING` | `git log --format=full a1f52c8..HEAD` (d28edad, b78f17e, a0ae858, 34335f3, 202f5b2, 1a32e92, bceae3e) | OK |
| 2 | Arranca **de verdad desde la ISO** en BIOS y UEFI a `-m 512` | `scripts/sprint4-boot/run-iso-bios-512mb.sh:26-30`, `run-iso-uefi-512mb.sh:34-40` (`-cdrom`, sin `-kernel`/`-initrd`); `evidence-final/bios-serial.log:1,22`, `uefi-serial.log:1-7,30` | OK |
| 3 | Marcadores de arranque completos y poweroff limpio | `bios-serial.log:1-18,100-102`; `uefi-serial.log:9-26,108-110` | OK |
| 4 | Módulos ATA realmente dentro del initramfs y en el manifiesto | `iso/tinyalpine-tinyalpine.manifest.txt:14-17`; `zstd -dc boot/initramfs.cpio.zst \| cpio -it` → `lib/modules/tinyalpine/{libata,libahci,ahci,ata_piix}.ko`; `build-initramfs.sh:151-174,216-224` | OK |
| 5 | El Torito BIOS **y** UEFI en la ISO | `xorriso -report_el_torito plain`: img 1 BIOS `/isolinux/isolinux.bin`, img 2 UEFI `/boot/efi.img` | OK |
| 6 | VARS de OVMF copiada (no se usa la de solo lectura) | `run-iso-uefi-512mb.sh:19-20,24,31` | OK |
| 7 | Hashes/tamaños reales = reporte y manifiesto | ISO `121634816 B` / `7d2b3fdd…a` (`manifest.txt:3-4`, `REPORT-013:55`); root.sqfs `103743488 B` / `971d2a44…` (`manifest.txt:12`, `REPORT-013:56`); glibc sqfs `2596864 B` / `a7c09abf…` (`manifest.txt:13`, `REPORT-013:61`); initramfs `f46dc9a1…` (`REPORT-013:57`) | OK |
| 8 | Memoria a 512 MB sin OOM | `bios-serial.log:34-37,83-89` (477 MB total, 25→27 usados, 441→426 disponibles, swap 119/0, zstd 119.2M); `uefi-serial.log:42-45,91-97` (471 MB, 20→21 usados, 440→426 disponibles, zstd 117.7M); sin `panic`/OOM en ninguno | OK |
| 9 | `tiny-sys` (zram / dry-run / service) | `bios-serial.log:43-48`; `uefi-serial.log:51-56`; `rc.init:43-48` | OK |
| 10 | `tiny-persist` guardado + restauración reales | `bios-serial.log:49-52` (121 archivos/65 dirs/32 symlinks/6049084 B verificados, `TINY_PERSIST_ROUNDTRIP_OK`); `uefi-serial.log:57-60`; `rc.init:52-70` | OK |
| 11 | `tiny-apk` ondemand/ephemeral y dos procesos compartiendo montaje | `bios-serial.log:57-72` (`refs=1 desmontado=false`, `refs=0 desmontado=true`, `TINY_APK_SECOND_DID_NOT_UNMOUNT_OK`, `TINY_APK_UNMOUNT_AFTER_LAST_USER_OK`); `uefi-serial.log:65-80`; justificado en `core-rs/src/apk/modes.rs:637-685` + `tiny-apk.rs:646-651` | OK |
| 12 | glibc aislada; base musl | `bios-serial.log:73-82`, `uefi-serial.log:81-90` (`GLIBC_IN_BASE_ABSENT_OK`, `BASE_INIT_MUSL_OK`, `GLIBC_ISOLATED_PROBE_OK`); `build-glibc-loader.sh:218-230` instala el probe solo en `/opt/glibc/bin` | OK |
| 13 | Tests Rust (musl declarados) | `cargo test --release --bins` en host: **106 OK** (10+71+6+14+5), 0 fallos; tests nuevos en `modes.rs:968-1111`, `init.rs:1002-1025`. El target musl no está instalado en el shell del revisor; el binario precompilado está evidenciado como musl dentro de la VM (`ldd /sbin/init` → `ld-musl`, `bios-serial.log:76-78`) | OK* |
| 14 | Guarda `rm -rf` y sus tests | `test-assemble-guard.sh`: 17 casos, `guard tests: all passed`; `bash -n` en todos los scripts, OK | OK |
| 15 | Licencia SPDX GPL-3.0-or-later en los 18 archivos modificados/nuevos | `head -3` de cada archivo del diff | OK |
| 16 | Sin binarios >1 MB versionados / sin secretos / árbol limpio | mayor archivo trackeado = 57.077 B (`core-rs/src/bin/tiny-persist.rs`); escaneo de patrones de secretos solo dio un falso positivo (`token.strip_prefix`); `git status` limpio | OK |

\* No se pudo recompilar para `x86_64-unknown-linux-musl` en el entorno del revisor (rustup/target ausente). No es un fallo de compilación: los artefactos musl existen y arrancan en la VM.

## 2. Hallazgos

### MAYOR-1 — La guarda de root compuesto no se aplica en la ruta real de stage2
`core-rs/src/bin/init.rs:896-899` ejecuta `if runtime_marker { return stage2(); }` **antes** de `early_mounts()` y antes de `detect_stage2(...)` (`:911-917`). Por tanto el filtro `root_composed && (...)` de `detect_stage2` (`:829-835`) queda cortocircuitado en el segundo `exec`: basta `/run/tinyalpine/booted`. Además `stage2()` (`:879-881`) solo avisa si `/` no es overlay/SquashFS, pero continúa. La afirmación de `REPORT-013:45` ("stage2 exige root compuesto") no se cumple como propiedad enforced.

- **Impacto observado:** nulo. `mark_booted()` se llama en `switch_root()` (`:872`) **después** de montar el overlay y hacer chroot; los logs confirman el orden (`switch root complete` → `exec real init /sbin/init` → stage2, `bios-serial.log:15-18`), así que el arranque probado es correcto.
- **Riesgo latente:** un marker preexistente/inyectado en el initramfs podría saltar directamente a stage2 con `/` en ramfs.
- **Recomendación:** mover la comprobación `root_is_composed()` al fast path (o hacer que `stage2()` aborte si `/` no está compuesto), y añadir un test que cubra el fast path.

### MAYOR-2 — La guarda de `rm -rf` es bypassable mediante symlink intermedio (TOCTOU)
`scripts/sprint4-boot/lib-guard.sh:75-78` solo comprueba `[ -L "$guard_path" ]` en el **último** componente; no resuelve los componentes intermedios. Verificado en vivo: con `parent -> /etc`, `ta_guard_rm_root "<tmp>/parent/guest-root"` devuelve 0 ("BYPASS: guard ACCEPTED"). `assemble-guest-root.sh:29-33` hace `ta_guard_rm_root` y después `rm -rf -- "$GR"`, con ventana TOCTOU entre ambos. La tabla de directorios prohibidos (`:66`) tampoco incluye `/home`, `/var`, `/opt`, `/mnt`, `/srv`.

- **Impacto observado:** nulo en el flujo probado; el valor por defecto es seguro.
- **Recomendación:** canonicalizar el prefijo existente (`realpath -m` / resolver componente a componente con `-L`) y revalidar todos los segmentos justo antes del `rm -rf`.

### MENOR-1 — `/dev/sr0` afirmado pero no mostrado en los logs
`REPORT-013:164` dice que el medio aparece como `/dev/sr0`. Ni `bios-serial.log` ni `uefi-serial.log` listan `/dev/sr0`: `rc.init:36` (`ls -l /dev/zram0 /dev/loop-control /dev/loop0 /dev/dri`) filtra otros dispositivos. La evidencia sí demuestra arranque desde ISO (`-cdrom` sin `-kernel` en los arneses, `BOOT_IMAGE=… initrd=` en la cmdline de GRUB, El Torito BIOS+UEFI, y `boot medium mounted at /media`), pero el nombre concreto del dispositivo es inferido. Sugerencia: imprimir `ls -l /dev/sr0` en `rc.init` o suavizar la redacción.

### MENOR-2 — Error de `release` ignorado cuando el comando también falla
`core-rs/src/apk/modes.rs:704-713`: si `ops.run` falla y `release` también falla, se descarta el error de `release` y se devuelve el `exit_code` del comando, pudiendo dejar un ref obsoleto. No underflow: `with_lock` (`:527-537`) solo escribe el contador si la acción tiene éxito y `release` usa `saturating_sub` (`:673`). Sugerencia: registrar el error de `release` aunque el comando fallara.

### NIT-1 — Modo `ondemand` acumula referencias sin ruta de desmontaje
`SharedSession::run` (`:696-702`) nunca llama a `release` para modos no auto-unmount, y `release` (`:665-685`) no desmonta cuando `remaining==0` si el modo no es `Ephemeral`. Cada ejecución incrementa el contador. En la evidencia solo hay una ejecución (`refs=1`), así que no hay fuga observable; documentar o añadir un comando explícito de release.

### NIT-2 — Verificación de los arneses ISO no cubre todos los marcadores
`run-iso-bios-512mb.sh:52-59` y `run-iso-uefi-512mb.sh:62-69` exigen `BOOT_TEXT_OK` etc. pero no `switch root complete`, overlay de 2 extensiones ni `GLIBC_ISOLATED_PROBE_OK`. Esos marcadores sí están en los logs y se revisaron aquí; reforzar el arnést sería conveniente.

### NIT-3 — Limitación de escritorio correctamente declarada
`evidence-final/desktop-serial.log:102` (`udevd not found`), `:114` (`DESKTOP_FAIL: no Wayland socket`), `:124-131` (libinput sin dispositivos, compositor con estado 1). `REPORT-013:312-320` (§10.1) declara explícitamente que el `guest-root` de este sprint se ensambló sin el binario `/sbin/udevd` y que el escritorio quedó verificado en Sprint 4; fuera del alcance de Sprint 5. `GLIBC_EXTENSION_MISSING` en `desktop-serial.log:82` es coherente: ese arranque usa solo la extensión root.

## 3. Veredicto

**APPROVED-WITH-NITS.** BIOS y UEFI arrancan realmente desde la ISO híbrida a 512 MB (El Torito + GRUB, sin `-kernel`), con init Rust, ZRAM zstd, overlay de 2 extensiones, stage2, `BOOT_TEXT_OK` y poweroff sin panic; `tiny-sys`, `tiny-persist`, `tiny-apk` (incluido el caso de dos procesos con refcount `flock`) y la extensión glibc aislada están evidenciados en ambos logs. Sin violación GPL, sin fallo de compilación musl, sin fallo de arranque observado y sin OOM. Los hallazgos MAYOR-1 y MAYOR-2 son brechas de diseño defensivo sin impacto en el arranque probado; se encolan como NITs a corregir, sin bloquear el merge.
