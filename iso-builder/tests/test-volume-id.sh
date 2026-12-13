#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# test-volume-id.sh - --volume-id validation, filesystem slug and GRUB escaping.
#
# Exit codes: 0 pass, 1 failure.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd -P)"
# shellcheck source=../../extensions/lib/common.sh
. "$ROOT/extensions/lib/common.sh"
# shellcheck source=../lib/volume-id.sh
. "$ROOT/iso-builder/lib/volume-id.sh"
# shellcheck source=../lib/boot-config.sh
. "$ROOT/iso-builder/lib/boot-config.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tinyalpine-volid.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0
ok()  { pass=$((pass + 1)); printf 'ok   %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL %s\n' "$1"; }

expect_valid() {
  if ta_volid_validate "$1"; then ok "accept volume-id: ${1:-<empty>}"; else bad "reject valid volume-id: ${1:-<empty>}"; fi
}
expect_invalid() {
  if ta_volid_validate "$1"; then bad "accept invalid volume-id: $1"; else ok "reject volume-id: $1"; fi
}

expect_valid "TINYALPINE"
expect_valid "Tiny Alpine v1"
expect_valid 'EVIL"; echo pwned; "'
expect_invalid ""
expect_invalid "-rf"
expect_invalid "/etc/passwd"
expect_invalid "../../etc/passwd"
expect_invalid "has/slash"
expect_invalid "$(printf 'bad\nvol')"
expect_invalid "$(printf 'tab\tvol')"
expect_invalid "ñandú"
expect_invalid "$(printf 'A%.0s' {1..33})"

# Slug must stay a safe single filename component.
evil='EVIL"; linux /pwned; ../../x'
slug="$(ta_volid_slug "$evil")"
case "$slug" in
  ""|.*|*/*|*-) bad "unsafe slug: $slug" ;;
  *[!a-z0-9._-]*) bad "slug has unsafe characters: $slug" ;;
  *) ok "slug is filesystem-safe: $slug" ;;
esac
[ "$(ta_volid_slug 'TINYALPINE')" = "tinyalpine" ] && ok "slug lowercases" || bad "slug lowercasing"

# GRUB escaping: the malicious value must stay one quoted argument and must
# not create a second linux/initrd/command line.
cfg="$TMP/grub.cfg"
ta_write_grub_cfg "$cfg" 'EVIL"; linux /pwned; echo "' 'console=ttyS0'
if ta_check_grub_cfg "$cfg"; then ok "escaped grub.cfg keeps search/linux/initrd contract"; else bad "escaped grub.cfg broke ta_check_grub_cfg"; fi
linux_lines="$(grep -Ec '^[[:space:]]*linux ' "$cfg" || true)"
[ "$linux_lines" -eq 1 ] && ok "exactly one linux line (no command injection)" || bad "expected one linux line, got $linux_lines"
initrd_lines="$(grep -Ec '^[[:space:]]*initrd ' "$cfg" || true)"
[ "$initrd_lines" -eq 1 ] && ok "exactly one initrd line" || bad "expected one initrd line, got $initrd_lines"
if grep -Fq -- '--label "EVIL\"' "$cfg"; then ok "label quote is escaped"; else bad "label quote was not escaped"; fi

# ISOLINUX config is written with the kernel paths.
ta_write_isolinux_cfg "$TMP/isolinux.cfg" 'console=ttyS0'
grep -Fq 'KERNEL /boot/bzImage' "$TMP/isolinux.cfg" && ok "isolinux kernel path" || bad "isolinux kernel path"
grep -Fq 'INITRD /boot/initramfs.cpio.zst' "$TMP/isolinux.cfg" && ok "isolinux initrd path" || bad "isolinux initrd path"

# build-iso.sh rejects an unsafe --volume-id with usage rc=2.
rc=0
PATH="/usr/bin:/bin" bash "$ROOT/iso-builder/build-iso.sh" --volume-id "/etc" --check >/dev/null 2>&1 || rc=$?
[ "$rc" -eq 2 ] && ok "build-iso rejects slash volume-id (rc=2)" || bad "build-iso slash volume-id rc=$rc (want 2)"
rc=0
PATH="/usr/bin:/bin" bash "$ROOT/iso-builder/build-iso.sh" --volume-id "-rf" --check >/dev/null 2>&1 || rc=$?
[ "$rc" -eq 2 ] && ok "build-iso rejects leading-dash volume-id (rc=2)" || bad "build-iso leading-dash volume-id rc=$rc (want 2)"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
