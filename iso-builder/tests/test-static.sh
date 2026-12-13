#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# test-static.sh - syntax, BIOS+UEFI ISO coherence and fail-closed guards.
#
# Exit codes: 0 pass, 1 failure.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd -P)"
# shellcheck source=../../extensions/lib/common.sh
. "$ROOT/extensions/lib/common.sh"
# shellcheck source=../../kernel/lib/iso-check.sh
. "$ROOT/kernel/lib/iso-check.sh"
# shellcheck source=lib/fixtures.sh
. "$SCRIPT_DIR/lib/fixtures.sh"
# shellcheck source=../lib/boot-config.sh
. "$ROOT/iso-builder/lib/boot-config.sh"
# shellcheck source=../lib/volume-id.sh
. "$ROOT/iso-builder/lib/volume-id.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-static.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0
ok()  { pass=$((pass + 1)); printf 'ok   %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL %s\n' "$1"; }

# 1. bash -n over every script in the two owned domains.
syntax_fail=0
while IFS= read -r f; do
  if bash -n "$f" 2>"$TMP/syntax.err"; then
    :
  else
    syntax_fail=$((syntax_fail + 1))
    printf 'FAIL bash -n %s\n' "${f#$ROOT/}"
    sed 's/^/     /' "$TMP/syntax.err"
  fi
done < <(find "$ROOT/kernel" "$ROOT/iso-builder" -type f -name '*.sh' | sort)
if [ "$syntax_fail" -eq 0 ]; then
  ok "bash -n clean for kernel/ and iso-builder/"
else
  bad "$syntax_fail script(s) failed bash -n"
fi

# 2. BIOS+UEFI coherence of a hybrid image: ISO9660, El Torito, MBR, GPT.
ta_fx_iso "$TMP/hybrid.iso" 136 136 section 1 1
ta_fx_iso "$TMP/gpt.iso" 136 0 gpt 1 1
size="$(stat -c '%s' "$TMP/hybrid.iso")"

[ "$(od -An -c -j 32769 -N5 "$TMP/hybrid.iso" | tr -d ' \n')" = "CD001" ] \
  && ok "ISO9660 CD001 signature at 0x8001" || bad "missing ISO9660 signature"
[ "$(od -An -tx1 -j 510 -N2 "$TMP/hybrid.iso" | tr -d ' \n')" = "55aa" ] \
  && ok "MBR 0x55AA signature" || bad "missing MBR 0x55AA"
if ta_iso_check_hybrid "$TMP/hybrid.iso" "$size"; then
  ok "El Torito BIOS+EFI hybrid accepted"
else
  bad "El Torito BIOS+EFI hybrid rejected"
fi
if ta_iso_check_hybrid "$TMP/gpt.iso" "$(stat -c '%s' "$TMP/gpt.iso")"; then
  ok "BIOS + GPT EFI system partition accepted"
else
  bad "BIOS + GPT EFI system partition rejected"
fi
[ "$(od -An -tx1 -j 512 -N8 "$TMP/gpt.iso" | tr -d ' \n')" = "4546492050415254" ] \
  && ok "GPT EFI PART header present" || bad "missing GPT EFI PART header"

# 3. grub.cfg locates the kernel through `search`.
cfg="$TMP/grub.cfg"
ta_write_grub_cfg "$cfg" "TINYALPINE" "console=ttyS0"
grep -Fq 'search --no-floppy --set=tiny_root --file /boot/bzImage' "$cfg" \
  && ok "grub.cfg searches /boot/bzImage" || bad "grub.cfg lacks search for kernel"
if ta_check_grub_cfg "$cfg"; then ok "grub.cfg passes ta_check_grub_cfg"; else bad "grub.cfg fails ta_check_grub_cfg"; fi

# 4. Fail-closed with a PATH that only has the scratch resolver.
bin="$TMP/bin"
mkdir -p "$bin"
resolver=""
for t in realpath readlink; do
  if command -v "$t" >/dev/null 2>&1; then resolver="$(command -v "$t")"; break; fi
done
if [ -n "$resolver" ]; then
  ln -s "$resolver" "$bin/$(basename "$resolver")"
  # The scripts resolve their own directory with dirname before any guard.
  if command -v dirname >/dev/null 2>&1; then
    ln -s "$(command -v dirname)" "$bin/dirname"
  fi
  rc=0
  PATH="$bin" /bin/bash "$ROOT/iso-builder/build-iso.sh" --check >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 3 ] && ok "build-iso --check exits 3 when tools are missing" \
                  || bad "build-iso --check missing-tools rc=$rc (want 3)"
  rc=0
  PATH="$bin" /bin/bash "$ROOT/iso-builder/build-initramfs.sh" \
    --init /bin/true --busybox /bin/true --extension /bin/true --out "$TMP/out" \
    >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 3 ] && ok "build-initramfs exits 3 when tools are missing" \
                  || bad "build-initramfs missing-tools rc=$rc (want 3)"
else
  printf 'skip missing-tools test (no realpath/readlink)\n'
fi

# 5. ta_require override enforces rc=3 directly.
rc=0
/bin/bash -c '. "$1/extensions/lib/common.sh"; . "$1/iso-builder/lib/contract.sh"; ta_require definitely-not-a-tool' _ "$ROOT" \
  >/dev/null 2>&1 || rc=$?
[ "$rc" -eq 3 ] && ok "ta_require contract rc=3" || bad "ta_require rc=$rc (want 3)"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
