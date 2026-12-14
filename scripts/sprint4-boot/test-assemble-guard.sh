#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# test-assemble-guard.sh - negative tests for ta_guard_rm_root.
#
# Exit codes: 0 all expectations met, 1 one or more guard regressions.

set -u
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
# shellcheck source=lib-guard.sh
. "$SCRIPT_DIR/lib-guard.sh"

failures=0

expect_reject() {
    if ta_guard_rm_root "$1" >/dev/null 2>&1; then
        echo "FAIL: expected rejection for ${1:-<empty>}"
        failures=$((failures + 1))
    else
        echo "ok: rejected ${1:-<empty>}"
    fi
}

expect_accept() {
    if ta_guard_rm_root "$1" >/dev/null 2>&1; then
        echo "ok: accepted $1"
    else
        echo "FAIL: expected acceptance for $1"
        failures=$((failures + 1))
    fi
}

expect_reject ""
expect_reject "relative/path"
expect_reject "./guest-root"
expect_reject "/"
expect_reject "/etc"
expect_reject "/etc/tinyalpine"
expect_reject "/usr"
expect_reject "/usr/local"
expect_reject "/usr/"
expect_reject "//tmp/guest-root"
expect_reject "/tmp"
expect_reject "/tmp/guest-root/"
expect_reject "/tmp/./guest-root"
expect_reject "/tmp/../etc"
expect_reject "/tmp/guest-root/.."
expect_reject "/run/tinyalpine"

tmp=$(mktemp -d "${TMPDIR:-/tmp}/ta-guard-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
ln -s /etc "$tmp/link"
expect_reject "$tmp/link"
# Intermediate (not final) symlinks must be rejected too: a symlinked parent
# would redirect the delete target.
ln -s /etc "$tmp/parent"
expect_reject "$tmp/parent/guest-root"
ln -s /usr "$tmp/usrlink"
expect_reject "$tmp/usrlink/guest-root"
# A real, nested directory is still accepted.
mkdir -p "$tmp/nested/deep"
expect_accept "$tmp/nested/deep/guest-root"
expect_accept "$tmp/guest-root"
expect_accept "/tmp/ta-guard-ok"

# Path components containing glob metacharacters must be rejected verbatim and
# never expanded by the component walk. Create literal `*`/`?`/`[` directories
# so an accidental expansion would match them; the guard must still refuse.
mkdir -p "$tmp/glob*dir/deep" "$tmp/q?dir/deep" "$tmp/br[ack]et/deep"
expect_reject "$tmp/glob*dir/deep/guest-root"
expect_reject "$tmp/q?dir/deep/guest-root"
expect_reject "$tmp/br[ack]et/deep/guest-root"

if [ "$failures" -ne 0 ]; then
    echo "guard tests: $failures failure(s)" >&2
    exit 1
fi
echo "guard tests: all passed"
