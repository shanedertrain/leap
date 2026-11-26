#!/usr/bin/env bash
# Generate the deterministic LEAP docs screenshot corpus.
#
# Usage:
#   bash scripts/docs/generate_screenshots.sh [--bin <path>] [--size WxH] [--x11] [scenario.json ...]
#
# - Runs each scenario in scripts/docs/scenarios/ against the leap-desktop binary.
# - Every scenario step writes PNGs under docs/assets/screenshots/.
# - Verifies every expected PNG exists and is non-empty after each scenario.
#
# --x11 uses env -u WAYLAND_DISPLAY WINIT_UNIX_BACKEND=x11 (auto-enabled when
# --x11 is passed or when Wayland monitors are asleep).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
BIN=""
SIZE="1440x900"
USE_X11=0
FILTER=()

while [ $# -gt 0 ]; do
  case "$1" in
    --bin)
      BIN="$2"; shift 2 ;;
    --size)
      SIZE="$2"; shift 2 ;;
    --x11)
      USE_X11=1; shift ;;
    --help|-h)
      grep '^#' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *)
      FILTER+=("$1"); shift ;;
  esac
done

# Auto-enable X11 fallback when Wayland monitors report asleep/locked.
if [ "$USE_X11" -eq 0 ] && [ -n "${WAYLAND_DISPLAY:-}" ]; then
  if command -v hyprctl >/dev/null 2>&1; then
    if hyprctl monitors -j 2>/dev/null | grep -qiE '"dpmsStatus":\s*(false|0)'; then
      USE_X11=1
    fi
  elif command -v swaymsg >/dev/null 2>&1; then
    if swaymsg -t get_outputs 2>/dev/null | grep -qiE '"(focused|active)":\s*false|"on":\s*false'; then
      USE_X11=1
    fi
  fi
fi

cd "$ROOT"
mkdir -p "$ROOT/docs/assets/screenshots"

if [ -z "$BIN" ]; then
  BIN="$ROOT/target/release/leap-desktop"
  if [ ! -x "$BIN" ]; then
    echo "[screenshots] building leap-desktop (release, offline, locked)..."
    cargo build --release --offline --locked --manifest-path "$ROOT/Cargo.toml" -p leap-app --bin leap-desktop
  fi
fi

SCENARIOS_DIR="$ROOT/scripts/docs/scenarios"
if [ "${#FILTER[@]}" -gt 0 ]; then
  SCENARIOS=()
  for f in "${FILTER[@]}"; do
    if [ -f "$f" ]; then
      SCENARIOS+=("$f")
    else
      f_abs="$SCENARIOS_DIR/$f"
      if [ -f "$f_abs" ]; then
        SCENARIOS+=("$f_abs")
      else
        echo "[screenshots] ERROR: scenario not found: $f" >&2
        exit 1
      fi
    fi
  done
else
  SCENARIOS=("$SCENARIOS_DIR"/*.json)
fi

rc=0
total=0
for scn in "${SCENARIOS[@]}"; do
  echo "[screenshots] running ${scn#$ROOT/}"
  if [ "$USE_X11" -eq 1 ]; then
    env -u WAYLAND_DISPLAY WINIT_UNIX_BACKEND=x11 "$BIN" --size "$SIZE" --script "$scn" || rc=1
  else
    "$BIN" --size "$SIZE" --script "$scn" || rc=1
  fi
  # Verify every screenshot declared by the scenario.
  missing=0
  while IFS= read -r path; do
    [ -z "$path" ] && continue
    total=$((total+1))
    full="$ROOT/$path"
    if [ ! -s "$full" ]; then
      echo "[screenshots] MISSING/EMPTY: $path" >&2
      missing=$((missing+1))
      rc=1
    else
      size=$(stat -c%s "$full" 2>/dev/null || stat -f%z "$full" 2>/dev/null || echo '?')
      echo "[screenshots]   ok $path ($size bytes)"
    fi
  done < <(python3 - "$scn" <<'PY'
import json, sys
scn = json.load(open(sys.argv[1]))
for step in scn.get("steps", []):
    if step.get("action") == "screenshot":
        print(step.get("path", ""))
PY
)
  if [ "$missing" -gt 0 ]; then
    echo "[screenshots] FAILED ${scn#$ROOT/}: $missing missing screenshot(s)" >&2
  fi
done

if [ "$rc" -eq 0 ]; then
  echo "[screenshots] corpus complete: $total PNG(s) verified under docs/assets/screenshots/"
else
  echo "[screenshots] corpus finished with errors (rc=$rc)" >&2
fi
exit "$rc"
