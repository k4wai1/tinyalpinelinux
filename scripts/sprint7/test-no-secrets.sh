#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# test-no-secrets.sh - fail if a tracked file leaks the external model API
# credentials or endpoint. Run before every commit.
#
# It looks for:
#   * "<key-name>=<non-empty value>"
#   * an "sk-" or 40+-char alphanumeric token after the key name
#   * the external endpoint host, assembled here so this script does not
#     match itself.
#
# Exit codes: 0 clean, 1 leak found, 2 not a git worktree.

set -u
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd -P)
cd "$ROOT" || exit 2
git rev-parse --is-inside-work-tree >/dev/null 2>&1 || {
    echo "not a git worktree: $ROOT" >&2
    exit 2
}

KEYVAR=OPUNL_API_KEY
HOST_PREFIX=op-unlimited
HOST="$HOST_PREFIX-$(printf '%s' server)"

leaks=0
report() {
    echo "SECRET-LEAK: $*" >&2
    leaks=1
}

mapfile -t files < <(git ls-files -z | tr '\0' '\n')
for f in "${files[@]}"; do
    [ -f "$f" ] || continue
    # Skip binary blobs quickly.
    if ! grep -Iq . "$f" 2>/dev/null; then
        continue
    fi
    if grep -nE "${KEYVAR}=[^[:space:]\"']+" "$f" >/dev/null 2>&1; then
        report "$f contains ${KEYVAR}=<value>"
    fi
    if grep -nE "${KEYVAR}[^[:space:]]*[[:space:]]+sk-[A-Za-z0-9]+" "$f" >/dev/null 2>&1; then
        report "$f contains an sk- token next to ${KEYVAR}"
    fi
    if grep -nE "${KEYVAR}[^[:space:]]*[[:space:]]+[A-Za-z0-9]{40,}" "$f" >/dev/null 2>&1; then
        report "$f contains a 40+-char token next to ${KEYVAR}"
    fi
    if grep -nF "$HOST" "$f" >/dev/null 2>&1; then
        report "$f contains the external endpoint host"
    fi
done

if [ "$leaks" -ne 0 ]; then
    echo "test-no-secrets: FAILED" >&2
    exit 1
fi
echo "test-no-secrets: clean (${#files[@]} tracked files scanned)"
