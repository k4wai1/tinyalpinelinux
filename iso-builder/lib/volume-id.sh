#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# volume-id.sh - safe handling of the ISO volume identifier (Domain E).
#
# The value reaches three sinks with different rules:
#   * a filename component (must not contain '/' or '..'),
#   * the xorriso argv (`-volid VALUE`, kept as one argument),
#   * a double-quoted GRUB string (`search --label "VALUE"`).
# Validate once, then derive a filesystem slug and a GRUB-escaped form so a
# crafted --volume-id cannot inject options, paths or GRUB commands.

# ta_volid_validate VALUE -> 0 if acceptable, 1 otherwise (never exits).
# Printable ASCII only, 1..32 bytes (ISO9660 level 3 limit), no '/', no
# control characters and no leading '-' (defense against option injection).
ta_volid_validate() {
  local v="$1" LC_ALL=C
  [ -n "$v" ] || return 1
  [ "${#v}" -le 32 ] || return 1
  # Reject anything outside printable ASCII 0x20..0x7e (newlines included).
  [[ "$v" == *[![:print:]]* ]] && return 1
  case "$v" in
    -*) return 1 ;;
    */*) return 1 ;;
  esac
  return 0
}

# ta_volid_slug VALUE -> lowercase, filesystem-safe filename component.
ta_volid_slug() {
  local v="$1" s
  s="$(printf '%s' "$v" | LC_ALL=C tr 'A-Z' 'a-z' \
       | LC_ALL=C sed 's/[^a-z0-9._-]/-/g; s/--*/-/g; s/^-//; s/-$//')"
  case "$s" in
    ""|"."|"..") s="tinyalpine" ;;
  esac
  printf '%s\n' "$s"
}

# ta_grub_quote VALUE -> escaped for use inside a GRUB double-quoted string.
# Backslash and double quote are the only characters GRUB treats specially
# inside a quoted string; escape both so the value stays a single argument.
ta_grub_quote() {
  local v="$1"
  v="${v//\\/\\\\}"
  v="${v//\"/\\\"}"
  printf '%s' "$v"
}
