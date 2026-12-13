#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# contract.sh - exit-code contract for the ISO builder (Domain E).
#
# build-iso.sh and build-initramfs.sh document: 0 ok, 1 verification error,
# 2 usage error, 3 missing tools. extensions/lib/common.sh:ta_require() exits
# 1, and extensions/ is outside this branch's file scope, so override it here
# (sourced after common.sh) to make every missing-tool path fail closed with
# rc=3. See docs/reports/REPORT-010-boot-and-usb-hardening.md.

ta_require() {
  local missing=() t
  for t in "$@"; do
    ta_have "$t" || missing+=("$t")
  done
  if [ "${#missing[@]}" -ne 0 ]; then
    printf '[iso] ERROR: missing required tools: %s (nothing was installed)\n' \
      "${missing[*]}" >&2
    exit 3
  fi
}
