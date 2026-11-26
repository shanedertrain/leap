#!/usr/bin/env bash
# Run full offline checks, rebuild release binaries, install into ~/.local/bin,
# and optionally relaunch the desktop review window.
#
# Usage:
#   bash scripts/dev_reinstall.sh [--skip-checks] [--relaunch]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SKIP_CHECKS=0
RELAUNCH=0

while [ $# -gt 0 ]; do
  case "$1" in
    --skip-checks) SKIP_CHECKS=1; shift ;;
    --relaunch)    RELAUNCH=1; shift ;;
    -h|--help)     grep '^#' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

cd "$ROOT"

if [ "$SKIP_CHECKS" -eq 0 ]; then
  bash scripts/check.sh
fi

cargo build --release --offline --locked -p leap-app -p leap-cli
mkdir -p "$HOME/.local/bin"
install -m 0755 target/release/leap-desktop "$HOME/.local/bin/leap-desktop"
install -m 0755 target/release/leap "$HOME/.local/bin/leap"

if [ "$RELAUNCH" -eq 1 ] || systemctl --user is-active --quiet leap-desktop-review.service 2>/dev/null; then
  systemctl --user stop leap-desktop-review.service 2>/dev/null || true
  systemd-run --user --collect --unit=leap-desktop-review "$HOME/.local/bin/leap-desktop" --demo
fi

echo "Installed leap & leap-desktop -> $HOME/.local/bin"
