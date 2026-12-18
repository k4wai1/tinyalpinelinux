<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — feat/stage-05.5-server-32mb-and-grub

- Base: `13ef398c` — HEAD: `4a21988` (`feat(stage5.5): measure 32 MB floor, tune small-RAM boot, add Wi-Fi/Grub prep`).
- Reviewer role: independent review (read-only; no code changes).
- **Verdict: APPROVED-WITH-NITS**
- **BLOCKERS: none.**

## Evidence / requirement check (summary)

Verified against `/home/usb/tmp/stage055/evidence/`:

- Final ladder RAM figures in `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:83-90`
  match `ladder-final2/m56-guest.txt`, `m64-guest.txt`, `m256-guest.txt`
  (56M `MemTotal 30388`, `MemAvailable 1416`, `Slab 8760`; 64M `38580/6636/9040`;
  256M `232808`, free used `27944`, `Slab 9132`). 32M has an empty serial log;
  48M panics with `System is deadlocked on memory`; 56M reaches SSH but is
  genuinely marginal (<1.5 MB available); 64M is stable. "56M marginal, 64M
  stable" is supported.
- `zram = full RAM` is visible in the final guest logs (`31117312 B` at 56M,
  `39505920 B` at 64M), and `tune_memory_pressure()` runs after `setup_zram()`
  and before coldplug/overlay (`core-rs/src/bin/init.rs:1176-1215`).
- Loopback evidence (`loopboot/result.txt`, `disk.uuid`) matches the report
  (`iso_uuid=a124ecd4-...`, `/dev/loop0` on `/host/boot/tinyalpine/tinyalpine.iso`,
  `SSHD_STARTED`).
- Wi-Fi/Ethernet evidence (`wifi-guest.txt`, `wifi2-guest.txt`) supports the
  presence of `iwlwifi`/`iwlmvm`/`r8169`, 13 `rtl8168*` firmware files and
  `iwlwifi-105-6.ucode.zst` (213898 B); `tiny-net detect` rc=0 without Wi-Fi
  and rc=3 with a clear message for scan without an interface.
- Host read-only check confirms `/dev/sdb` is 0 B with no partition and the real
  boot partition is `/dev/sda1` UUID `6e0a5834-e71a-41fb-822c-d4bd915d5c7d`.
  The report honestly documents the sdb1 mismatch.
- Honest limitations are stated: zstd-only kernel backend (also confirmed in
  `kernel/configs/tinyalpine.config:88-93`), no real Wi-Fi hardware test, GRUB
  install not applied (sudo password required), no `sdb1`.
- SPDX headers present in all changed/new files; `bash -n`/`sh -n` pass.

## NITS

1. **Report slabinfo attribution mismatch** — `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:96-125`.
   The table labelled "64 MB" is from `ladder-final/m64-guest.txt` (older ISO run:
   `MemAvailable 540 kB`, `zs_handle-zram0 2560`, `lsm_inode_cache 2375`,
   `dentry 641`), not from the final ISO's `ladder-final2/m64-guest.txt`
   (`MemAvailable 6636 kB`, `zs_handle-zram0 512`, `lsm_inode_cache 811`,
   `dentry 727`). The table's headline conclusion (`kernfs_node_cache` ~1.8 MB,
   `SUnreclaim` ~7.9 MB) still holds, but the data source should be corrected.
   Requirement also asked for slabinfo top on the smallest booting size (56M);
   it exists in `ladder-final2/m56-guest.txt` but is not shown in the report.

2. **Final ladder omitted 40M** — `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:83-90`,
   evidence `ladder-final2/` has no `m40-*`. 40M was only run pre-change
   (`ladder-baseline`, `ladder-final`). Either re-run 40M on the final ISO or
   state explicitly that it was not re-run (32M and 48M bracket it).

3. **Test-count claim** — `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:213` says
   `cargo test ... --bin init` produced "20 passed", but `init.rs` defines 14
   `#[test]` functions (the 20-test suite is `tiny-persist.rs`). Correct the
   command/count. (My local `cargo test` did not complete within 120 s on this
   small host while compiling dependencies; no compile error observed in review.)

4. **Baseline 56M row conflates runs** — `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:30`:
   baseline `ladder-floor/m56-guest.txt` had `MemAvailable 0 kB`; the "~1.4 MB
   available" figure is from the optimized final run. Phrase as baseline result
   plus post-optimization note.

5. **Ladder scripts** —
   - `scripts/boot-ladder-qemu.sh:26`: default `ISO` path uses `/home/usb/tmp/stage05/...`
     (stale) while the rest uses `stage055`.
   - `scripts/boot-ladder-qemu.sh:51` and `scripts/boot-ladder-disk-qemu.sh:51`:
     `pkill -TERM -f '^qemu-system-x86_64'` kills every QEMU on the host, not
     just this script's PID. Safer to kill only `$QEMU_PID`.
   - `scripts/boot-ladder-disk-qemu.sh:55`: comment says "256 MiB raw disk" but
     code builds a 1 MiB + 160 MiB = 161 MiB disk.

6. **GRUB installer idempotency / safety hardening** —
   `scripts/grub/install-tinyalpine-grub.sh`:
   - lines 34-40: rerunning overwrites the pristine backups (and `cp -a` into an
     existing `$BACKUP/boot_tinyalpine` nests a copy). Skip backup if it already
     exists or refuse to overwrite.
   - lines 60-78: predictable `/tmp/tinyalpine-grub-entries.$$` written as root
     (symlink risk; no cleanup trap on failure); use `mktemp`.
   - lines 63-78: only `menuentry "TinyAlpine...` blocks are stripped, so the
     template's comment header is appended again on every run (comments
     accumulate; menuentries are idempotent). Strip previous TinyAlpine comment
     block too or generate only menuentry blocks.
   - line 82: unconditional `chmod 644 /etc/default/grub` can override a custom
     mode; not needed if only appending/sed-ing.

7. **`--firmware-extra` edge cases** — `scripts/sprint7/build-unified-iso.sh:319-325`:
   a nonexistent directory is silently skipped rather than erroring; a trailing
   slash makes `${fw#"$FIRMWARE_EXTRA"/}` strip only one slash and corrupt `rel`;
   `add_mount` canonicalizes the host path (`:398`) but the original
   `$FIRMWARE_EXTRA` string is passed to the container, so symlink/relative
   paths can mismatch. Normalize at argument validation.

8. **Rust edge cases** — `core-rs/src/bin/init.rs:264-270`: discontinuous zram
   sizing at the 128 MiB boundary (127 MiB → 127 MiB zram, 128 MiB → 64 MiB);
   acceptable for the target range but add a boundary test or clarify intent.
   `core-rs/src/bin/init.rs:382-391`: `write_sysctls` retains only the last
   error, losing earlier failures if both writes fail.

9. **Server `tinyalpine.wifi=1` branch not exercised in boot evidence** —
   `scripts/sprint4-boot/rc.init:637` uses substring grep (would also match
   `tinyalpine.wifi=10`); `wifi2-serial.log` still shows
   `WIFI_DISABLED: mode=server` (booted without the flag), so only the manual
   `mac80211_hwsim` + `tiny-net detect` path is evidenced, not an actual boot
   with `tinyalpine.wifi=1` invoking `wifi_setup`.

10. **Comment clarity** — `scripts/sprint4-boot/assemble-guest-root.sh:47-50`
    says staying on v3.22 "keeps the firmware packages that still ship
    iwlwifi-105", but the server package list only adds `linux-firmware-rtl_nic`;
    `iwlwifi-105` is injected later from `linux-firmware-other` via
    `--firmware-extra`. The comment should say so.

---

## Re-review — `a58b712` (on top of `4a21988`)

- Scope: read-only review of `git show a58b712`, current files, evidence in
  `/home/usb/tmp/stage055/evidence/`; no QEMU run.
- **Verdict: APPROVED-WITH-NITS** (no blockers).

### NIT status

- Report slabinfo now matches `ladder-final2/m64-guest.txt` (`zs_handle 512`,
  `lsm_inode 811/1022`, `dentry 727/1260`); 56M profile described; 40M ladder
  row added; 20 tests explained as 14 init + 6 coldplug; baseline 56M
  `MemAvailable 0 kB` clarified. **Fixed** (provenance note below).
- Ladder scripts: default ISO variable now `stage055`, both scripts kill only
  their own QEMU pid (TERM + KILL escalation), disk comment matches 161 MiB.
  **Fixed** (header comment nit below).
- GRUB installer: pristine backups kept on rerun, `mktemp` + cleanup trap,
  marked BEGIN/END block replaced idempotently, no unconditional
  `chmod 644 /etc/default/grub`. **Fixed** (report wording nit below).
- `--firmware-extra`: non-directory errors out, trailing slash stripped.
  **Fixed** for normal absolute paths (canonicalization nit below).
- `init`: 128 MiB zram boundary documented and tested; every failed sysctl
  logged and first error returned. **Fixed**.
- `rc.init`: `tinyalpine.wifi=1` matched as a whole token; `wifi6-serial.log`
  shows `WIFI_MODALIASES`/`WIFI_DRIVER_MATCH`, no `WIFI_DISABLED`, and
  `SSHD_STARTED`; `ladder-final3` supports 32/40/48 fail, 56 marginal,
  64/256 stable. **Fixed**.
- Regression checks: `cargo test --target x86_64-unknown-linux-gnu --bin init`
  → 20 passed; `iso-builder/tests/run-tests.sh` → 3 suites passed;
  `bash -n`/`sh -n` clean; `git diff --check` clean.

### Remaining NITs

1. `scripts/boot-ladder-qemu.sh:14` — header still documents the stale
   default `/home/usb/tmp/stage05/...`; actual default at line 26 is `stage055`.
2. `scripts/sprint7/build-unified-iso.sh:321,419,439` — trailing slash is
   stripped, but the path is not canonicalized before being passed into the
   container while `add_mount` mounts the canonical path; relative/symlink
   `--firmware-extra` can still mismatch. Validation also only runs inside the
   root-has-firmware branch (`:312,319`).
3. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:206-207` — still says only
   `menuentry "TinyAlpine...` blocks are replaced; installation now replaces
   the marked BEGIN/END block.
4. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:81,89-91,97` — cites ISO
   `fdfa114...` / `ladder-final2`; current ISO is `c17cb1e1...` (build-opt5)
   and `ladder-final3` differs slightly while supporting the same conclusions
   (56M marginal, 64M/256M stable). Optional provenance note.

---

## Final confirmation — `be9520a` (on top of `a58b712`)

- Scope: read-only review of `git show be9520a`, current files, evidence in
  `/home/usb/tmp/stage055/evidence/`; no QEMU run.
- **Verdict: APPROVED-WITH-NITS** (no blockers).

### NIT status

1. `scripts/boot-ladder-qemu.sh:14` — header now documents `stage055`,
   matching the default at `:26`. **Fixed**.
2. `scripts/sprint7/build-unified-iso.sh:87-91` — `--firmware-extra` has its
   trailing slash stripped, is validated as a directory, and is canonicalized
   with `pwd -P` before `add_mount` (`:422`) and the container argument
   (`:442`). **Fixed**.
3. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:206-208` — install step now
   mentions the marked `# BEGIN/END tinyalpine` block replaced by
   `scripts/grub/install-tinyalpine-grub.sh:76-104`. **Fixed**.
4. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:81,89-91,97,101-119` — ISO
   hash is now `c17cb1e1...` (matches `sha256sum` of
   `/home/usb/tmp/stage055/iso/tinyalpine-server-x86_64.iso`); the ladder
   table and 56M profile match `ladder-final3`. **Mostly fixed**; one stale
   cell remains (below).

### Remaining NIT

1. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:106` — the 64 MB slabinfo
   table still shows `kmalloc-32 949 1024` (from `ladder-final2/m64-guest.txt`);
   `ladder-final3/m64-guest.txt` has `kmalloc-32 1024 1024` (and orders
   `lsm_inode_cache` before `kmalloc-32`). All other rows match `final3`.

Checks: `bash -n` clean on the changed scripts; `git diff --check` clean.

---

## Revisión de corrección — `f815dd1` (rama `fix/stage-05.5-baremetal-init-sigsegv`, sobre `b95ced5`)

- Revisor independiente: `openkodo/deepseek-v4.1-flash-1214` (sólo lectura; sin
  QEMU).
- **Veredicto: APPROVED-WITH-NITS** (sin bloqueantes).

### Verificado

- Alcance: el commit toca sólo 7 ficheros esperados (`core-rs/src/bin/init.rs`,
  `core-rs/src/coldplug.rs`, `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md`,
  `iso-builder/README.md`, `iso-builder/build-iso.sh`,
  `scripts/grub/40_custom.tinyalpine.template`,
  `scripts/sprint4-boot/rc.init`).
- `klog()` es totalmente fallible (sin `Mutex` global), escribe `/dev/tty0`,
  `/dev/console` opcional y `/dev/kmsg`; no quedan
  `print!`/`println!`/`eprintln!`/`dbg!` en `init.rs` ni `coldplug.rs`;
  `coldplug::info/warn` se enrutan a `super::info/warn`. Marcadores
  `[INIT-STEP]` cubren zram, cada SquashFS, extensions, tune-memory, coldplug,
  overlay, switch-root, stage2 y exec de rc.init.
- `rc.init` sondea `ttyS0` antes de añadirlo al `tee` y cae a `/dev/tty0` si
  falla; sin tuberías rotas con `ttyS0` muerto. Plantilla: Debug con
  `panic=0`, las otras con `panic=-1`, las tres con `printk.devkmsg=on`.
- Licencia SPDX `GPL-3.0-or-later` en los 7 ficheros modificados.
- ISO: SHA-256 real
  `7df38da43178343420d19f6b578542dcfda8955edb40a348fe58ddd3091289ca`
  (36 700 160 bytes), `root.sqfs` `0486e90c...`, binario `init` y `/sbin/init`
  del invitado `5efaf539...` static-pie musl, sin `NEEDED` ni AVX.
- Evidencia QEMU+KVM sin UART (`-serial none`) por GRUB/ext4: SSH OK,
  `uart:unknown`, `ttyS0_write_rc=1`, `tee /dev/tty0`, zram 512 MiB,
  `Attempted to kill init`=0; 64M/256M, Wi-Fi (`tinyalpine.wifi=1`) y Debug
  (`panic=0`, `tinyalpine.shell=1`) conformes; escalera 32/40/48 fallan,
  56M marginal, 64M/256M estables, cifras coinciden con
  `/home/usb/tmp/stage055/evidence/fix/`. Instalador GRUB sin cambios
  inseguros. Nota de discrepancia zram y instalación pendiente en sección 11.5
  y 11.6 del reporte son honestas.

### NITs

1. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:362` — `free -m` decía
   `usada 33`; la evidencia final muestra `used 29`. **Corregido** en el
   commit de registro.
2. `docs/reports/REPORT-STAGE-05.5-32MB-GRUB.md:336-338` — aclarar que en el
   initramfs medium el binario es `/usr/lib/tinyalpine/init` (`/init` es el
   script `init-media.sh` de 5153 bytes) y en `root.sqfs` es `/sbin/init`.
   **Corregido** en el commit de registro.
3. `core-rs/src/bin/init.rs:1141-1144` — los marcadores intermedios
   `switch-root mounts moved` y `switch-root devices mounted` se emiten cuando
   `/dev` ya se movió a `/newroot/dev`, por lo que no llegan a `/dev/kmsg` ni
   a `/dev/tty0` (26 entradas en dmesg frente a 28 en serie en el arranque con
   UART; se pierden con UART muerta). Los marcadores clave
   `switch-root begin/chroot ready/done` sí sobreviven, así que el requisito
   se cumple; queda como mejora opcional futura (fd abierto o rutas
   `/newroot/dev/...`).
