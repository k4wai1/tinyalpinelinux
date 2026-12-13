#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

WORKTREE_BASE="../tinyalpine-worktrees"
mkdir -p "$WORKTREE_BASE"

# Asegura rama integration actualizada desde main
git checkout main
git branch -f integration main

# Crea ramas y worktrees aislados para las investigaciones paralelas
BRANCHES=(
  "research/tinycore-corepure64"
  "research/alpine-musl-apk"
)

for branch in "${BRANCHES[@]}"; do
  wt_dir="$WORKTREE_BASE/${branch//\//-}"
  if [ ! -d "$wt_dir" ]; then
    git worktree add -b "$branch" "$wt_dir" main
    echo "[OK] Worktree listo: $wt_dir -> rama $branch"
  else
    echo "[SKIP] Worktree ya existe: $wt_dir"
  fi
done

git worktree list
