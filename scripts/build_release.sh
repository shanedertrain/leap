#!/usr/bin/env bash
# Build an offline LEAP release bundle.
set -euo pipefail

cd "$(dirname "$0")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
ARCH="$(uname -m)"
OUT="dist/leap-${VERSION}-${ARCH}"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"

echo "Building LEAP ${VERSION} (${ARCH})..."
cargo build --release --offline --locked -p leap-cli -p leap-app

rm -rf "$OUT"
mkdir -p "$OUT/docs"

cp "$TARGET_DIR/release/leap" "$OUT/leap"
cp "$TARGET_DIR/release/leap-desktop" "$OUT/leap-desktop"

cp LICENSE "$OUT/LICENSE"
[ -f THIRD_PARTY_NOTICES.md ] && cp THIRD_PARTY_NOTICES.md "$OUT/THIRD_PARTY_NOTICES.md" || echo "note: THIRD_PARTY_NOTICES.md not present, skipping"
[ -f README.md ] && cp README.md "$OUT/README.md"
[ -d docs ] && cp -r docs/. "$OUT/docs/" || echo "note: docs/ not present, skipping"

cp packaging/linux/leap-desktop.desktop "$OUT/leap-desktop.desktop"
cp packaging/linux/io.github.leap_stats.Leap.metainfo.xml "$OUT/io.github.leap_stats.Leap.metainfo.xml"
cp packaging/linux/leap.svg "$OUT/leap.svg"

# Write SHA256SUMS (excluding the file itself)
( cd "$OUT" && find . -type f ! -name SHA256SUMS.txt | sort | xargs sha256sum ) > "$OUT/SHA256SUMS.txt"

if [ -n "${LEAP_GPG_KEY:-}" ]; then
  gpg --armor --detach-sign --yes --local-user "$LEAP_GPG_KEY" "$OUT/SHA256SUMS.txt"
  echo "Signed SHA256SUMS.txt.asc with $LEAP_GPG_KEY"
fi

echo "Release staged at $OUT"
