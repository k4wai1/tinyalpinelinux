<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REVIEW — `feat/stage-05-server-release-e2e`

- Base: `2b036e2`
- Head audited: `7c0cc99`
- Worktree: `/home/usb/tinyalpine-worktrees/feat-stage-05-server-release-e2e`
- Reviewer: read-only subagent audit (no QEMU, no heavy builds)
- Date: 2026-12-18
- **Verdict: `APPROVED-WITH-NITS`**

## Blockers

None.

No GPL-3.0-or-later violation, no musl/static-binary failure, no QEMU boot
or kernel panic failure, and no severe RAM regression. Real measurements in
the evidence logs show ~25.5 MB (BIOS) and ~28 MB (UEFI) idle used, both under
32 MB.

## Stage 5 requirement verification

| # | Requirement | Result | Evidence / notes |
|---|---|---|---|
| 1 | Certified Server edition, <32 MB idle with network+SSH up, direct ISO boot QEMU+KVM `-enable-kvm -cpu host`, no external `-kernel` | PASS | `scripts/e2e-server-qemu.sh:123-132` boots `-cdrom` with `-enable-kvm -cpu host`; `bios-serial.log`/`bios-ssh.log` show `DHCP_OK`, `SSHD_STARTED`, `CONSOLE_SHELL_READY`, then `free -m` used=25 MiB (`IDLE_USED_KB=25492`, `IDLE_RAM_OK`, `IDLE_RAM_FREE_OK`). UEFI measurement `UEFI_IDLE_USED_KB=27972`. Both < 32768 kB. |
| 2 | Full CI kernel has Bluetooth (`btusb`/`bluetooth`) and UVC (`uvcvideo`) as `=m`; clean boot loads none of `snd`/`bridge`/`veth`/`btusb`/`bluetooth`/`uvcvideo`/`cifs`/`nfs`; on-demand load+unload via `tiny-mod-trigger` for bluetooth, camera, audio, cifs, nfs, docker | PASS with NIT | CI run `50236687004` kernel config extracted from tarball has `CONFIG_BT=m`, `CONFIG_BT_HCIBTUSB=m`, `CONFIG_MEDIA_SUPPORT=m`, `CONFIG_USB_VIDEO_CLASS=m`, and the modules exist. `bios-ssh.log`/`e2e-run-final.log`: `CLEAN_BOOT_MODULES_OK`; load/unload for all six classes reports `TRIGGER_*_LOAD_RC_OK`, `LOAD_*_OK`, `TRIGGER_*_UNLOAD_RC_OK`, `UNLOAD_*_OK`; final `/proc/modules` has the class modules removed. See NIT-5 for noisy first-pass FATAL lines and harmless leftover helpers. |
| 3 | Fail-fast kernel↔modules verification in ISO assembly | PASS with NIT | `scripts/sprint7/build-unified-iso.sh:182-222` aborts on version-directory mismatch and on `vermagic` mismatch; `evidence/verify-mismatch.log` records the abort (`bzImage is '6.18.66-tinyalpine' but /lib/modules has '6.18.67-tinyalpine'`). Reproduced veridically on the CI `.ko.zst` sample: `vermagic=6.18.67-tinyalpine SMP preempt mod_unload`. See NIT-1 (derives kernel version from config, not directly from bzImage; samples one module). |
| 4 | Hybrid BIOS+UEFI server ISO with MBR; CI job builds `tinyalpine-server-x86_64.iso` with `tinyalpine.mode=server` | PASS with NIT | `e2e-run-final.log`: ISO9660 signature, MBR 0x55AA, El Torito BIOS+UEFI structure, `.sha256` sidecar all OK; BIOS and OVMF pflash UEFI boots both show `tinyalpine.mode=server` in `/proc/cmdline`, `BOOT_MODE=server`, `WIFI_DISABLED`, `SOUND_DISABLED`. CI workflow job `iso-server` at `.github/workflows/build-artifacts.yml:242-322` passes `--iso-name tinyalpine-server-x86_64.iso --cmdline-extra "tinyalpine.mode=server"`. See NIT-2 (CI job's own assertions are weak). |
| 5 | Real tooling invariants: static-pie NEEDED=0 binaries; modprobe paths through `modprobe-ta`; `.ko.zst` only; exclusions honored | PASS with NIT | `evidence/static-binaries.txt` and re-check of actual CI binaries: `init`, `tiny-apk`, `tiny-net`, `tiny-sys`, `tiny-persist`, `tiny-mod-trigger` are `static-pie linked`, `readelf -d ... NEEDED` count 0, SHA-256 matches guest logs. `bios-ssh.log`: `/sbin/modprobe -> modprobe-ta`, `/usr/lib/kmod/modprobe -> ../../sbin/modprobe-ta`, `/sbin/modprobe-ta` executable, `KO_ZST_COUNT=210`, `EXCLUSIONS_CONF_OK`; `modprobe-ta` overlay is intact. See NIT-3 (cmdline exclusion persistence not exercised by Stage 5 E2E and has a globbing edge). |
| 6 | Real `tiny-apk` HTTPS update and add into persistent ext4; cold USB persistence with baked `tinyalpine.persist=UUID=<uuid>` surviving two cold boots, no save flag; legacy vfat hook skipped | PASS | `persist-boot1-ssh.log`: `tiny-apk update` verifies v3.22 main/community signatures; `tiny-apk add ... tzdata` creates layer `tzdata-2026f-r0.sqfs` under `/mnt/persist/cache/layers`; boot 2 restores root file, direct persistent file, `world` and layer from ext4 `/dev/sda1` mounted on `/run/tinyalpine/persist`. Serial logs show `USB_PERSIST_HOOK_SKIPPED` on both boots and no `USB_PERSIST_COLD_FAIL`. |
| 7 | No regression in staging-in-RAM detection, `LD_LIBRARY_PATH` in `tiny-apk run`, loop image protection, documented `tiny-persist tui`, exit codes 0/1/2/3; SPDX; no GPLv3-incompatible deps | PASS | Unchanged code/tests remain present (`core-rs/src/bin/init.rs:1027-1039` stage2 fast path; `core-rs/src/bin/tiny-apk.rs:1710-1722` `LD_LIBRARY_PATH`; loop protection `core-rs/src/bin/tiny-apk.rs:752-800,1055-1060,1179`; `tiny-persist` `tui` in help at `core-rs/src/bin/tiny-persist.rs:1322,1426` and docs REPORT-009; exit-code contract test at `tiny-persist.rs:2277`). All 9 changed files carry `SPDX-License-Identifier: GPL-3.0-or-later`; no dependency/Cargo changes. `git diff --check` clean; `bash -n`/`sh -n` pass; `kernel/build.sh --check` reports READY; `test-no-secrets.sh` clean (198 files). |
| 8 | Evidence honesty | PASS | All claims checked against `/home/usb/tmp/stage05/evidence/e2e/` logs and `e2e-run-final.log`: 34 `ok` lines, 0 `FAIL` lines, summary hashes match CI artifact `07ea0438...` and persist variant `385c282c...`/image `937a1829...`/UUID `8c8a92fd...`/token `PERSIST-1797574961-261034`. Static-binary evidence matches actual CI artifacts. `verify-mismatch.log` matches the verifier's error format. No overclaim found. Note: local `iso/tinyalpine-server-x86_64.iso` is a separate local build (`78707150...`); the E2E and summary correctly used the CI artifact (`07ea0438...`), so there is no claim mismatch. |

## NITS (non-blocking)

- **NIT-1 (P2, verification gap):** `verify_kernel_modules` derives the expected
  kernel release only from `KERNEL_CONFIG` (`scripts/sprint7/build-unified-iso.sh:171-194`),
  not from `bzImage` itself, and checks `vermagic` on only one `.ko*` sample
  (`:195-220`). A mixed tarball whose config and modules agree but whose
  `bzImage` differs would pass; a bad module later in the tree could also pass.
  Also silent success when `MODULES_DIR` has no version directory (`:184-186`).
  Consider reading the version banner from `bzImage` and/or checking several
  modules; fail if modules were expected but none found.
- **NIT-2 (P2, weak CI assertions):** The `iso-server` job only checks that
  `xorriso -report_el_torito | grep 'El Torito'` matches and prints selected
  manifest lines (`.github/workflows/build-artifacts.yml:303-311`). It does not
  assert `cmdline ... tinyalpine.mode=server`, hybrid BIOS+UEFI/MBR structure
  via `kernel/lib/iso-check.sh`, or the sidecar hash. Local E2E proves these,
  but CI itself should fail closed on them.
- **NIT-3 (P2, cmdline exclusions):** `apply_cmdline_exclusions` uses unquoted
  `for module in $value` (`scripts/sprint4-boot/rc.init:50-54`), which is still
  subject to pathname expansion when a pattern contains `*` (explicitly allowed
  by the sanitizer at `:54`). Use `set -f` around the loop or a `while IFS=,
  read` loop. Also the Stage 5 E2E only checks that the exclusion file is
  non-empty (`scripts/e2e-server-qemu.sh:301`); no Stage 5 E2E assertion
  exercises `tinyalpine.exclude=` persistence into the file or a refused load.
- **NIT-4 (P3, harness robustness):** Guest binary hash comparison is silently
  skipped when `$CORE_DIR/init` is absent (`scripts/e2e-server-qemu.sh:430`);
  make a missing `CORE_DIR` a failure. `wait_ssh` (`:134-147`) does not check
  whether QEMU already exited/timed out, so a failed boot can spin for the full
  70 attempts (up to ~350 s with 3 s SSH connect timeouts) beyond the QEMU
  `timeout`.
- **NIT-5 (P3, module unload noise/leftovers):** Two-pass unload in
  `tiny-mod-trigger` (`core-rs/src/bin/tiny-mod-trigger.rs:155-181`) emits
  kernel `modprobe: FATAL: Module ... is in use` lines on the first pass for
  audio (seen in `bios-ssh.log`), though the second pass removes them and the
  trigger returns 0. Unload also leaves helper modules such as `grace`, `llc`
  and `nf_defrag_ipv4/6` loaded; E2E assertions only check class modules
  (`scripts/e2e-server-qemu.sh:357-392`). Not a Stage 5 regression, but the
  unload output could be ordered/quieted and cleanup checked if desired.
- **NIT-6 (P3, packaging/validation):** `build-unified-iso.sh` installs
  `APK_PKGS` (now including `zstd`, `binutils`/`strings`, `kmod`) only when
  `mksquashfs`, `xorriso` or `mkfs.vfat` is missing (`scripts/sprint7/build-unified-iso.sh:162-166`);
  a prebuilt image with those three but without `zstd`/`strings` would fail
  verification with a confusing error. Top usage comment (`:9-20`) also omits
  the new `--iso-name`/`--cmdline-extra` options. In
  `iso-builder/build-iso.sh:119-130`, `--iso-name` validation does not reject
  whitespace/newlines/leading `-` (trusted CI input, low risk); the `--cmdline-extra`
  check only rejects newlines (`:255-262`).
- **NIT-7 (P3, malformed persist spec):** `lookup_persist_device` with an empty
  `UUID=`/`LABEL=` value can canonicalize `/dev/disk/by-uuid/` or
  `/dev/disk/by-label/` (a directory) and return it as the device
  (`core-rs/src/bin/init.rs:729-743`); a `..` in the value is also not
  rejected. Boot cmdline is trusted, so low risk, but rejecting empty/unsafe
  values would be cleaner. `find_ext_device` scans only top-level `/dev` block
  nodes (`:696-724`), missing mapper devices if udev is absent.
- **NIT-8 (P3, evidence polish):** `bios-qemu.err` contains benign host-side
  QEMU PipeWire warnings (`pw.conf ... can't load config client.conf`); they
  are not guest failures. Passing an explicit null audiodev avoids noisy
  evidence stderr.

## Checks run by reviewer

- Read all changed files and evidence logs listed in the task.
- `bash -n` on `kernel/build.sh`, `scripts/sprint7/build-unified-iso.sh`,
  `scripts/e2e-server-qemu.sh`, `iso-builder/build-iso.sh`,
  `iso-builder/lib/boot-config.sh`; `sh -n` on `rc.init`,
  `assemble-guest-root.sh`, `modprobe-ta`.
- `./kernel/build.sh --check` → `STATUS: READY` (including all new BT/UVC keys).
- `file`/`readelf -d`/`sha256sum` on actual CI release binaries → six
  static-pie executables with `NEEDED` count 0, hashes match evidence.
- CI artifact kernel tarball config and module tree inspected (BT/UVC `=m`,
  module present, vermagic matches).
- `git diff --check 2b036e2..HEAD`; SPDX check on all 9 changed files;
  `scripts/sprint7/test-no-secrets.sh` → clean (198 files).
