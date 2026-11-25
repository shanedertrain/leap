# Reproducible build

LEAP builds fully offline from a clean checkout. The pinned toolchain is **Rust 1.98.0** (stable, edition 2024). Cargo.lock is committed and must be honored with `--locked`.

## Prerequisites

- Rust 1.98.0 installed via rustup (`rustup toolchain install 1.98.0`), with the default profile.
- No network access required at any step once the registry/vendored sources are present.

## Build and verify

Run from the repository root:

```bash
# 1. Run the workspace test suite (offline, locked)
cargo test --workspace --offline --locked

# 2. Build the release binaries (offline, locked)
cargo build --release --offline --locked

# 3. Build the release artifacts
bash scripts/build_release.sh

# 4. Package the source archive
bash scripts/package_source.sh

# 5. Verify artifact checksums
sha256sum -c dist/leap-<version>-<arch>/SHA256SUMS.txt
sha256sum -c dist/SHA256SUMS.txt
```

Checksums are written by the release scripts: `scripts/build_release.sh` emits `dist/leap-<version>-<arch>/SHA256SUMS.txt` and `scripts/package_source.sh` emits `dist/SHA256SUMS.txt`. Verify both after every release build. These are distinct from `tests/fixtures/nist/SHA256SUMS.txt`, which checksums the NIST StRD reference fixtures (11/11 verified).

Note: there is no license-audit script in this tree (`scripts/audit_licenses.py` does not exist); attribution and license texts are tracked in `LICENSE` and the source repository. Do not invent or substitute an audit step — run only the steps listed above.

## Expected outputs

- `target/release/leap-desktop` — GUI application binary
- `target/release/leap` — command-line binary (`leap --help`)
- Release archive and checksums as produced by the packaging scripts

## GPL-3.0 source delivery obligations

LEAP is licensed under **GPL-3.0-or-later** (see `LICENSE`). Any conveyance of the application — binary or modified source — must include the corresponding source code or a written offer valid for at least three years. Ship:

- The full source tree (or an offer), with this `docs/REPRODUCIBLE_BUILD.md` build recipe.
- `LICENSE` (the full GPL-3.0-or-later license text).
- Any source-offer text used in standalone binaries.

Do not convey modified or unmodified copies without complying with the GNU General Public License version 3 or later, as summarized in `LICENSE` and `LICENSING.md`. This document summarizes obligations; it is not legal advice.

## Offline guarantees

All shipped functionality is 100% offline: no accounts, no cloud services, no external API calls. Builds use only pinned, locked dependencies; do not remove `--offline --locked` from the commands above.
