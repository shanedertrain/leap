#!/usr/bin/env bash
# Create a GPL-3.0 Corresponding Source archive via git archive.
set -euo pipefail

cd "$(dirname "$0")/.."

VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
OUT="dist/leap-${VERSION}-src.tar.gz"

mkdir -p dist
rm -f "$OUT"
git archive --format=tar.gz --prefix="leap-${VERSION}/" -o "$OUT" HEAD

( cd dist && sha256sum "$(basename "$OUT")" > SHA256SUMS.txt )

echo "Source archive written: $OUT"
echo "Checksums written: dist/SHA256SUMS.txt"
