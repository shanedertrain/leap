# Reproducible build and release

LEAP builds fully offline from a clean checkout of this repository. The pinned
toolchain is **Rust 1.98.0** (stable, edition 2024). `Cargo.lock` is committed
and must be honored with `--locked`; do not substitute a different toolchain or
update the lockfile for a release build.

## Prerequisites

- Rust 1.98.0 via rustup: `rustup toolchain install 1.98.0 --profile minimal`,
  then confirm `rustc --version` and `cargo --version` both report `1.98.0`.
- Python 3.12+ for the license/notice audit step.
- `bash` and coreutils `sha256sum` for the packaging and checksum steps.
- After the toolchain and crate sources are present locally, no step below needs
  network access. Crate sources must already be in the local cargo registry
  cache (or a vendored directory configured in `.cargo/config.toml`);
  `--offline` makes cargo fail rather than fetch.

## Offline build and verification

Run from the repository root. Every cargo command is offline and locked:

```bash
# 1. Verify the pinned toolchain
rustc --version   # rustc 1.98.0 ...
cargo --version   # cargo 1.98.0 ...

# 2. Run the full workspace test suite
cargo test --workspace --offline --locked

# 3. Build the release binaries
cargo build --release --offline --locked

# 4. Verify the license and notice inventory
python3 scripts/audit_licenses.py --check

# 5. Build the release artifacts (binaries, notices, checksums)
bash scripts/build_release.sh

# 6. Package the corresponding source archive
bash scripts/package_source.sh

# 7. Verify the published checksums
sha256sum -c SHA256SUMS.txt
```

Steps 5 and 6 write `SHA256SUMS.txt` into the directory holding the artifacts
they produce; run step 7 from that directory and expect `OK` for every line.
These release checksums are distinct from `tests/fixtures/nist/SHA256SUMS.txt`,
which checksums the NIST StRD reference fixtures (verified 11/11).

Reproducibility means the same source revision, toolchain and lockfile produce
equivalent release artifacts on a clean machine. Byte-for-byte identity is not
promised for signed/notarized output or archive container metadata; record any
such differences instead of hiding them.

## Expected outputs

- `target/release/leap-desktop` — native GUI application (`leap-desktop --demo`
  loads the built-in engineering demo dataset).
- `target/release/leap` — command-line interface (`leap --help`).
- Release archives and `SHA256SUMS.txt` from `scripts/build_release.sh`.
- Corresponding-source archive and its checksum from `scripts/package_source.sh`.

## GPL-3.0-or-later source delivery obligations

LEAP is licensed under **GPL-3.0-or-later** (see `LICENSE`). Any conveyance of
the application — binaries or modified source — must satisfy GNU GPL version 3
or later. In practice, ship:

- The complete corresponding source code, or a written offer valid for at least
  three years, including the build scripts (`scripts/`), `Cargo.toml`,
  `Cargo.lock`, and this `docs/REPRODUCIBLE_BUILD.md` recipe so recipients can
  rebuild the exact release.
- `LICENSE` (the full GPL-3.0-or-later text) and `THIRD_PARTY_NOTICES.md`
  (attribution and license texts for bundled third-party components).
- A copy of the license with every binary distribution, and notices for every
  modified file. Modified versions must be marked as such and carry the same
  license; no additional restrictions may be imposed.

The GPL grants recipients the right to run, study, share and modify the work.
Distribution via an installer, archive or repository must not add terms that
withhold those rights. This summary is not legal advice; consult `LICENSING.md`
and the license text for the binding terms.

## Offline guarantees

All shipped functionality is 100% offline: no accounts, no cloud services, no
telemetry, no external API calls. Builds use only pinned, locked dependencies.
Keep `--offline --locked` on every command above so a release build can never
silently resolve a different dependency graph.

## Release signing

`scripts/build_release.sh` signs `SHA256SUMS.txt` with the maintainer's GPG key
when the `LEAP_GPG_KEY` environment variable is set.

- **Maintainer signing key:** `Cameron Basham (LEAP release signing) <cambash23@gmail.com>`
- **Key ID:** `8B08FF00398163AE`
- **Fingerprint:** `2E42CC548906C94F307308D08B08FF00398163AE`

To sign and verify a release bundle:

```bash
LEAP_GPG_KEY=8B08FF00398163AE bash scripts/build_release.sh
bash scripts/package_source.sh
gpg --armor --detach-sign --yes --local-user 8B08FF00398163AE dist/SHA256SUMS.txt

# Recipient verification:
(cd dist/leap-1.1.0-x86_64 && gpg --verify SHA256SUMS.txt.asc SHA256SUMS.txt && sha256sum -c SHA256SUMS.txt)
(cd dist && gpg --verify SHA256SUMS.txt.asc SHA256SUMS.txt && sha256sum -c SHA256SUMS.txt)
```

*(Historical note: the initial `v1.0.0` tag was cut under an explicit unsigned
owner-waiver prior to key generation; `v1.1.0` and subsequent releases are
GPG-signed with key `8B08FF00398163AE`.)*
