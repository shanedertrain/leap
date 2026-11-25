#!/usr/bin/env bash
# Record a scripted LEAP desktop demo/promo video directly from leap-desktop's
# lossless framebuffer capture and encode to H.264 MP4 via ffmpeg.
#
# Usage:
#   bash scripts/record_demo.sh [scenario.json] [output.mp4] [fps] [WxH]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SCENARIO="${1:-$ROOT/scripts/scenarios/promo_tour.json}"
OUTPUT="${2:-$ROOT/target/ui-verify/leap_promo.mp4}"
FPS="${3:-15}"
SIZE="${4:-1440x900}"

FRAMES_DIR="$(mktemp -d "${TMPDIR:-/tmp}/leap-frames-XXXXXX")"
trap 'rm -rf "$FRAMES_DIR"' EXIT

mkdir -p "$(dirname "$OUTPUT")"

echo "[record_demo] building leap-desktop..."
cargo build --offline --locked --manifest-path "$ROOT/Cargo.toml" -p leap-app --bin leap-desktop

echo "[record_demo] running scenario: $SCENARIO -> frames in $FRAMES_DIR"
"$ROOT/target/debug/leap-desktop" \
  --size "$SIZE" \
  --script "$SCENARIO" \
  --record-frames "$FRAMES_DIR"

FRAME_COUNT=$(ls -1 "$FRAMES_DIR"/frame_*.png 2>/dev/null | wc -l || true)
if [ "$FRAME_COUNT" -eq 0 ]; then
  echo "[record_demo] ERROR: no frames captured" >&2
  exit 1
fi
echo "[record_demo] captured $FRAME_COUNT frames; encoding $OUTPUT at ${FPS} fps..."

ffmpeg -y -framerate "$FPS" -i "$FRAMES_DIR/frame_%06d.png" \
  -vf "pad=ceil(iw/2)*2:ceil(ih/2)*2" \
  -c:v libx264 -pix_fmt yuv420p -crf 18 -movflags +faststart \
  "$OUTPUT"

echo "[record_demo] wrote $OUTPUT ($FRAME_COUNT frames)"
