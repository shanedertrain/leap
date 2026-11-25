# R10 — Packaging, Security & Licensing (G1 research)

Scope: clean offline installation for Linux x86-64, macOS arm64 (initial matrix; other arches deferred), graphics fallback constraints, file-import/deserialization threat model, SBOM/license-notice delivery pipeline, reproducible build verification plan. Coordinate with R03 (dependency/distribution inventory). Initial target matrix documented in PACKAGING.md (documented).

Environment note: this sandbox has NO network access and no toolchain builds were executed. Every external version/URL claim is marked `documented` from planning docs or `blocked/deferred`; nothing here is `independently_verified`. No benchmark numbers are invented.

## Question and scope

Can the product ship as a fully offline, signed, license-compliant desktop application (Windows x86-64, Linux x86-64, macOS arm64) with a reproducible build and a threat model covering import/deserialization? Full scope: installation proof per OS, graphics/fallback, SBOM + notices, license compatibility, reproducibility. Non-goals: actual binary builds (blocked offline), owner-managed signing certificates (not available), full fuzz corpora (deferred to G2/G3).

## Candidate versions / links / licenses (documented, unverified online)

| Item | Status |
|---|---|
| GPL-3.0-or-later application license | Proposed, pending exact compatibility audit + owner approval (LICENSING.md, documented). Not a legal determination. |
| MIT/BSD/Apache-2.0 deps | Commonly compatible with GPLv3 combined works, subject to notices (documented). Apache-2.0 not compatible with GPL-2.0-only. |
| cargo-deny / cargo-about | Named in LICENSING.md as tool candidates; exact versions blocked (offline). |
| spdx.org license listing | Reference in PACKAGING/LICENSING; offline verification deferred. |
| python-build-standalone | Candidate redistributable Python runtime (UPSTREAM_REUSE.md, documented); exact release versions blocked offline. |
| AppImage / MSI / DMG | Candidate installer formats (PACKAGING.md, documented); no builds executed. |

## Source files and dependency graph

No Cargo workspace exists yet in this repo (verified locally by directory listing: no `Cargo.toml`, no `crates/`, no `apps/`). Packaging/security inputs: PACKAGING.md, SECURITY.md, LICENSING.md, UPSTREAM_REUSE.md, ARCHITECTURE.md (documented). The dependency graph is therefore unknown until G2 establishes the workspace; final SBOM must be generated from `cargo metadata`/lockfile after G2 (documented; blocked offline).

## Commands and environments

Offline planning-only verification; no builds attempted (no toolchain, no network). Recorded commands for owner/G2 execution (documented expectations, not run here):

- `cargo metadata --locked` + `cargo deny check` / `cargo about` for SBOM + license inventory (deferred; requires toolchain).
- `cargo build --release` with `locked` lockfile + deterministic settings (`-C target-cpu=generic`, no unsupported instruction sets) — deferred.
- Clean-machine install tests per target OS (PACKAGING.md): fresh user, network disabled, full vertical slice, reboot/reopen, uninstall/reinstall, paths with spaces/unicode, read-only install dir, constrained disk, DPI, graphics fallback — deferred to G3 (blocked: no hardware/OS images available).
- SBOM generation (e.g., CycloneDX/SPDX from cargo lockfile) — deferred, exact tool version offline-unknown.

## Results with raw artifacts

Raw artifacts produced in this worktree: `report.md` (this file) and `threat_model.json`. No benchmarks, no installs, no scans executed — all marked accordingly.

### Clean offline installation requirements (documented)

- Initial matrix: Windows x86-64 signed installer + portable option; Linux x86-64 AppImage or distro package (evaluate glibc/graphics); macOS arm64 signed/notarized app bundle (PACKAGING.md, documented). Intel macOS/Linux arm64 deferred pending actual support/demand.
- No separate Rust/Python/R/CUDA/account/server/network install. If a provider is required, bundle a pinned redistributable runtime (python-build-standalone candidate — documented, not verified) with compatible wheels/native libs, notices, per-OS/arch builds, and verify native BLAS/runtime linkage and CPU baseline. Avoid unsupported instruction sets.
- No runtime pip/conda on launch. Measure installer size and startup impact on clean machines. Document actual minimum OS/driver versions and fallback.
- Release pipeline: lockfiles (cargo + provider lockfiles), source recipes, SBOM, license-notice inventory, deterministic settings where possible, artifact hashes, signed artifacts, build provenance. Nondeterministic signing/notarization documented, not claimed byte-identical. Public CI without private credentials except protected signing steps.
- Clean-machine test per target: fresh environment, network disabled, launch, full vertical slice + every advertised bundled provider, export, reboot/reopen, uninstall/reinstall without unexpected data deletion; spaces/unicode paths, non-admin user, read-only install dir, constrained disk, DPI and graphics fallback; verify no external requests; record installer size, runtime RAM, cold startup, security scan results.

### Graphics fallback constraints (documented; no prototypes run)

- rsplot + egui/eframe + wgpu is the leading candidate (MASTER_PLAN.md, documented); not frozen.
- Dense layers need GPU buffer allocation budgets, dirty updates and device-loss release; a supported fallback path must exist (e.g., CPU/raster rendering) and must be exercised in G3 clean-machine tests (VISUALIZATION_ENGINE.md, documented).
- Same plot specification drives on-screen and export; export must not rely on screen capture (documented). f64-origin precision with explicit fallback to CPU rendering on unsupported GPU.
- Clean-machine tests must include DPI and graphics-fallback scenarios (PACKAGING.md, documented). No fallback performance numbers exist yet (blocked).

### Threat model (see threat_model.json)

Assets, trust boundaries, threats and mitigations are codified in threat_model.json. Key invariants (documented from SECURITY.md): default no network, no telemetry, no autorun; no user data outside device without explicit opt-in; bounded import size/nesting/allocation; canonical containment for archives (reject absolute/parent paths and links, size/file-count/ratio limits); versioned schema, no pickle/executable payloads; restricted formula AST + read-only scoped SQL; plugin trust prompts and capability checks; resource budgets and cancellation; immutable snapshots + durable manifest + recovery tests; pinned lockfiles, SBOM, signed releases; redacted exports with spreadsheet formula-injection warning. Subprocesses are trusted unless the OS sandbox is verified — do not claim portable isolation by mere spawning of children. Signing secrets separate from CI; restricted release authorization.

### SBOM / license-notice delivery pipeline (documented; blocked offline)

- Tools: cargo-deny + cargo-about (LICENSING.md, documented; versions unverified offline).
- Pipeline design: lockfile-driven SBOM (SPDX/CycloneDX) + per-file SPDX + THIRD_PARTY_LICENSES.md, ACKNOWLEDGMENTS.md, LICENSE, NOTICE included in installers and source distributions. Final gate reviews actual shipped artifact and SBOM (not just source manifest) — required before release.
- Unknown licenses block integration; narrow approved exceptions only.
- Legal review required for ambiguous combinations; not assumed legal.

### Reproducible build verification plan (documented; unverified offline)

- Pin lockfiles; record source/revisions and build recipes; enable deterministic flags where possible; publish artifact hashes and provenance (e.g., in-toto/SLSA-style attestations); verify reproducibility by independent rebuild and hash comparison before release signing.
- Explicitly document nondeterministic portions (signing, notarization, timestamps) rather than claim full byte-identical reproducibility.
- Offline verification of this plan in this sandbox is impossible; the first rebuild test must happen on clean CI runners with network-disabled steps.

## Alternatives and tradeoffs

- Static single-binary vs installer: installer adds signing/notarization complexity but is required for the initial matrix (PACKAGING.md, documented).
- AppImage (portable, low install gate) vs distro packages (trusted install points, more maintenance) — evaluate glibc compatibility per PACKAGING.md.
- Bundled Python provider vs native Rust-only: bundling adds size/startup and per-OS native-lib inventory burden; native-only must keep capability honest.
- cargo-deny/cargo-about vs manual notice: tooling reduces error rate but must be reviewed (LICENSING.md).
- Signed installer vs portable: installer adds trust-setup burden; portable simplifies offline test but still needs signing.

## Failures and uncertainty

- No OS/hardware validation was performed; no install/launch results exist (offline sandbox).
- No dependency versions or crate metadata were inspected; R03 must supply the pinned dependency inventory and R10 must consume it.
- GPL-3.0-or-later choice is pending owner approval and qualified legal review; do not ship before bucket resolution.
- SBOM tooling versions unverified.
- graphics fallback performance unmeasured.

## Risk / maintenance

- GPL attribution errors: mitigation via cargo-about/cargo-deny + manual gate on actual shipped artifact (documented).
- Bundle size/startup regression: measure at G3 clean machine; gate on installer size and startup.
- Signing key compromise: separate signing from CI; restricted release authorization.
- Licensing drift as dependencies update: dependency update review + SBOM refresh each release.

## Recommended decision and proposed ADR

Adopt GPL-3.0-or-later pending owner approval and independent legal review; adopt cargo-deny/cargo-about-based SBOM + THIRD_PARTY_LICENSES.md delivery as the candidate pipeline (documented, pending R03 integration); adopt installer-signed/notarized builds as release path. Proposed ADR: "Release packaging: signed installers, offline-first, lockfile + SBOM + notices, reproducibility verified by independent rebuild" — await owner approval at G2.

## Follow-up tasks

- R03: pin exact dependency inventory and file-level license texts; feed R10 the SBOM pipeline (allowed paths: research/results/R03/, research/results/R10/).
- G2/G3: clean-machine installation test per target OS and graphics fallback (allowed path: research/results/R10/ + packaging artifacts).
- G3: threat-model review at G2; adversarial file corpus and fuzzing before alpha (allowed path: research/results/R10/).
- G6: artifact signing/notarization, provenance and SBOM verification (blocked until owner certificates exist).
