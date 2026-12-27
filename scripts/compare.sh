#!/bin/sh
# Plays your working copy against main on this machine. Run it before opening a PR.
#   scripts/compare.sh [referee.match options]      for example: --games 400
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'git worktree remove --force "$work/main" 2>/dev/null || true; rm -rf "$work"' EXIT
base=$(git rev-parse --verify -q origin/main || git rev-parse main)
git worktree add -q --detach "$work/main" "$base"
(cd "$work/main/engine" && CARGO_TARGET_DIR="$work/target" cargo build --release --quiet)
cp "$work/target/release/tripawn" "$work/champion"
(cd engine && cargo build --release --quiet)
cp engine/target/release/tripawn "$work/candidate"
python3 -m referee.match "$work/candidate" "$work/champion" "$@"
