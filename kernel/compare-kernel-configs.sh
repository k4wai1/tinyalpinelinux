#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# compare-kernel-configs.sh - Compare the published kernel .config of two
# Tiny Core CorePure64 releases for the TinyAlpine project (Domain A / kernel).
#
# Background: Tiny Core ships kernels built with CONFIG_IKCONFIG unset, so the
# configuration cannot be recovered from vmlinuz via scripts/extract-ikconfig.
# Instead we fetch the per-release configs published under:
#   <mirror>/<series>.x/x86_64/release/src/kernel/...
#
# The script also proves the "no embedded config" finding by attempting an
# IKCFG_ST marker scan, and emits diffs of enabled (=y) and modular (=m)
# symbols between the two releases.
#
# Usage:
#   ./compare-kernel-configs.sh [SCRATCH_DIR]
#
# Defaults: SCRATCH_DIR=/tmp/opencode/tinycore-audit
# Env:
#   TC_MIRROR   base mirror (default http://tinycorelinux.net)
#
# Exit codes: 0 ok, non-zero on download/parse failure.

set -euo pipefail

SCRATCH="${1:-/tmp/opencode/tinycore-audit}"
MIRROR="${TC_MIRROR:-http://tinycorelinux.net}"

# series -> "kernel-version|config-relative-path"
declare -A CFG=(
  [16]="6.12.11|16.x/x86_64/release/src/kernel/config-6.12.11-tinycore64"
  [17]="6.18.35|17.x/x86_64/release/src/kernel/linux-6.18.35/config-6.18.35-tinycore64"
)
SERIES_LIST=(16 17)

log()  { printf '[config] %s\n' "$*"; }
fail() { printf '[config] ERROR: %s\n' "$*" >&2; exit 1; }

mkdir -p "$SCRATCH"
command -v curl >/dev/null || fail "curl is required"

# ---- Fetch and cache each published config --------------------------------
for s in "${SERIES_LIST[@]}"; do
  IFS='|' read -r kver cfgpath <<< "${CFG[$s]}"
  dst="$SCRATCH/config${s}.published"
  if [ ! -s "$dst" ]; then
    log "fetching config for ${kver}-tinycore64 (series ${s}.x)"
    curl -fsSL --max-time 180 -o "$dst" "$MIRROR/$cfgpath" \
      || fail "could not fetch config for series $s"
  fi
  grep -q "^# Linux/x86 ${kver} Kernel Configuration" "$dst" \
    || log "warning: header not matching ${kver} in $dst (continuing)"
done

# ---- Prove that the config is NOT embedded in vmlinuz ---------------------
echo
echo "=== Embedded-config check (CONFIG_IKCONFIG) ==="
for s in "${SERIES_LIST[@]}"; do
  img="$SCRATCH/series$s/dist/vmlinuz64"
  if [ -f "$img" ]; then
    if grep -aboq 'IKCFG_ST' "$img"; then
      echo "series $s: IKCFG_ST marker present (config embedded)"
    else
      echo "series $s: no IKCFG_ST marker -> CONFIG_IKCONFIG not set (config not embedded)"
    fi
  else
    echo "series $s: vmlinuz64 not present in scratch (run audit-tinycore.sh first)"
  fi
done

cfg16="$SCRATCH/config16.published"
cfg17="$SCRATCH/config17.published"

# ---- Symbol universe comparison -------------------------------------------
count_syms() { grep -cE "^CONFIG_[A-Z0-9_]+=" "$1" || true; }
enabled()    { grep -E '^CONFIG_[A-Z0-9_]+=y$' "$1" | sort; }
modular()    { grep -E '^CONFIG_[A-Z0-9_]+=m$' "$1" | sort; }
unset()      { grep -E '^# CONFIG_[A-Z0-9_]+ is not set$' "$1" | sed 's/^# //; s/ is not set$//' | sort; }

echo
echo "=== Symbol totals ==="
printf '%-8s %8s %8s %8s %8s\n' series '=y' '=m' 'unset' 'total'
for s in "${SERIES_LIST[@]}"; do
  f="$SCRATCH/config${s}.published"
  printf '%-8s %8s %8s %8s %8s\n' "$s" \
    "$(enabled "$f" | wc -l)" \
    "$(modular "$f" | wc -l)" \
    "$(unset "$f" | wc -l)" \
    "$(count_syms "$f")"
done

# ---- Diffs of enabled and modular symbols ---------------------------------
outdir="$SCRATCH/config-diff"
mkdir -p "$outdir"

enabled "$cfg16" > "$outdir/enabled16"
enabled "$cfg17" > "$outdir/enabled17"
modular "$cfg16" > "$outdir/modular16"
modular "$cfg17" > "$outdir/modular17"

comm -13 "$outdir/enabled16" "$outdir/enabled17" > "$outdir/enabled.added-in-17"
comm -23 "$outdir/enabled16" "$outdir/enabled17" > "$outdir/enabled.removed-in-17"
comm -13 "$outdir/modular16" "$outdir/modular17" > "$outdir/modular.added-in-17"
comm -23 "$outdir/modular16" "$outdir/modular17" > "$outdir/modular.removed-in-17"

echo
echo "=== Enabled (=y) changes 16 -> 17 ==="
echo "added:   $(wc -l < "$outdir/enabled.added-in-17")"
echo "removed: $(wc -l < "$outdir/enabled.removed-in-17")"
echo "=== Modular (=m) changes 16 -> 17 ==="
echo "added:   $(wc -l < "$outdir/modular.added-in-17")"
echo "removed: $(wc -l < "$outdir/modular.removed-in-17")"

echo
echo "Full lists written under: $outdir"
log "done."
