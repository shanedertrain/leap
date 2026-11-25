# R03 — Upstream reuse & license audit

**Mission:** R03 Upstream reuse & license audit (G1 research).
**Date:** 2026-11-25 (UTC)
**Environment:** offline sandbox, git worktree, no network access. No upstream repository was cloned, fetched or inspected in this session. Every claim about upstream source, license texts, crate versions, dependency graphs or APIs is marked `blocked/deferred` and requires an online fetch at a pinned revision. Claims derived from this repository's own planning documents are labeled `documented (repo)`.

## Question and scope

Which of the upstream candidates in `UPSTREAM_REUSE.md` (Octa, Densa, Rerun, rsplot, GPUI Component, egui, jamovi/JASP, NIST Dataplot, Arrow/Polars/DataFusion, and the listed plotting/numeric candidates) may be adopted, adapted, studied or rejected for a GPL-3.0-or-later Rust-first native statistical application, with GPL-3.0-or-later compatibility, crate/file boundary rules, and an exact revision-pinning checklist. Scope is the eight required candidates plus Arrow/Polars/DataFusion: Octa, Densa, Rerun, rsplot, GPUI, JASP/jamovi, NIST, Arrow/Polars/DataFusion.

## Status summary

No upstream source was fetched. No license text was verified at a pinned revision in this session. Therefore no candidate can be marked `independently_verified` or `prototype_tested`. Every license and version claim below is `documented` only insofar as it is repeated from this repository's planning documents (UPSTREAM_REUSE.md, LICENSING.md, ARCHITECTURE.md), or is explicitly marked blocked. Per UPSTREAM_REUSE.md, "Candidate descriptions reflect prior investigation and are not verified compatibility findings."

## Candidate inventory (required scope)

| # | Candidate | Repository (as documented in UPSTREAM_REUSE.md, unverified) | Candidate use (as documented) |
|---|-----------|---------------------------------------------------------------|-------------------------------|
| 1 | Octa | https://github.com/thorstenfoltz/octa | File adapters, spreadsheet UX, undo, CLI, packaging; inspect row-major CellValue and Glow backend coupling |
| 2 | Densa | https://github.com/densa-rs/densa | Arrow adapters, GridSource/GridModel, paged grid, incremental views, M4 time series, frame handoff |
| 3 | Rerun | https://github.com/rerun-io/rerun | Cargo-layer checks, blueprints, view registry, selection, GPU architecture; domain temporal store not canonical table |
| 4 | rsplot | https://github.com/physwkim/rsplot | Scientific plot model, wgpu renderer, dirty updates, axes; verify precision, licensing, egui/wgpu compatibility |
| 5 | GPUI Component | https://github.com/duo/gpui-component | Docking, desktop components, keyboard editing; check repo redirects, GPU interoperability |
| 6 | JASP | https://github.com/jasp-stats/jasp-desktop | Statistical descriptors and reactive report UX; audit copyleft before copying code |
| 7 | jamovi | https://github.com/jamovi/jamovi | Statistical descriptors and reactive report UX; audit copyleft before copying code |
| 8 | NIST Dataplot | https://github.com/usnistgov/dataplot | Engineering statistics, published numerical references; verify file-level rights |
| 9 | Arrow Rust | https://github.com/apache/arrow-rs | Canonical buffers; version compatibility and copies |
| 10 | Polars | https://github.com/pola-rs/polars | Query engine; compare version compatibility and copies |
| 11 | DataFusion | https://github.com/apache/datafusion | Query engine; compare version compatibility and copies |

## GPL-3.0-or-later compatibility analysis (policy-level, pending upstream text)

Per LICENSING.md: MIT/BSD and Apache-2.0 are commonly compatible with GPLv3 combined works subject to their obligations; Apache-2.0 is not compatible with GPL-2.0-only; MPL/LGPL have conditions; GPL-2.0-or-later may permit GPLv3 election; AGPL has special network-interactive obligations; do not assume a subprocess removes copyleft; separate mere aggregation from combined derivative work via actual integration and legal review; no copying GPL-incompatible or unlicensed code; attribution alone is insufficient.

Policy-level conclusions (all require upstream license-text verification at pinned revisions):

- **Apache-2.0 / MIT / BSD candidates** (expected for Arrow, Polars, DataFusion, egui, and likely rsplot/GPUI/Densa — up to verification): compatible with GPL-3.0-or-later, retain copyright/NOTICE notices, preserve modified-file notices, supply corresponding source and build scripts under applicable terms.
- **Octa:** expected per repo inventory; license NOT verified. Do not adopt until license text fetched at pinned commit. Glow backend coupling is a GPU-backend dependency (documented risk); adapter layer must keep Glow out of canonical dataset/analysis crates.
- **Rerun:** expected per repo inventory; license NOT verified. Rerun is a domain-specific temporal entity store, not a canonical table; do not substitute for canonical dataset model. If adopted, keep it in a UI/adapter layer only.
- **rsplot:** scientific plot model candidate; precision, licensing and egui/wgpu compatibility unverified.
- **GPUI Component:** docking/desktop components; repo redirects and GPU interoperability unverified; macOS/Linux heavy. Must verify before any adoption.
- **JASP / jamovi:** statistical descriptors and reactive report UX; repo inventory explicitly warns to audit copyleft before copying code. JASP is GPL-licensed in spirit of an open statistical frontend; jamovi uses LGPL-family/GPL components (exact SPDX NOT verified). Do NOT copy code until exact license texts and file-level exceptions are inspected at pinned revisions. Independent implementation of algorithms with citations is acceptable subject to rights.
- **NIST Dataplot:** engineering statistics and published numerical references; file-level rights unverified. Data/figures and code must be inventoried separately. NIST handbook/StRD content is reference/citation material, not source code.
- **Arrow / Polars / DataFusion:** Apache-2.0-family expected (per general knowledge and LICENSING.md policy), but exact license, version compatibility, and copy semantics remain unverified. Query-engine decision (DataFusion vs Polars) is pending workload measurements per MASTER_PLAN.md and is NOT made here.

**Blocked:** no upstream license text, version number, crate dependency graph, file list, or asset list was inspected in this session. Every item marked "expected" above is a hypothesis, not a finding.

## Source files / dependency graph

**Blocked (no network).** Exact crate trees, dependency graphs and file paths for Octa, Densa, Rerun, rsplot, GPUI Component, JASP/jamovi, NIST Dataplot, Arrow/Polars/DataFusion are unknown in this session. Required files/commands per candidate (all blocked/deferred):

- Fetch exact repo tarball/git archive at pinned commit; inspect `LICENSE`/`NOTICE`/`COPYING*`, `Cargo.toml`, `Cargo.lock`, file-level SPDX headers, third-party assets.
- Run `cargo tree`/`cargo metadata` on each crate to build the exact dependency graph.
- Record crate boundary: which crates are importers/imported, which are UI-coupled (e.g., Glow, wgpu, GPUI), which are data-only.
- For Octa: inspect `CellValue` row-major layout and Glow coupling; do not inherit canonical model blindly.
- For Densa: inspect `GridSource`/`GridModel` crate boundaries, maturity and Arrow adapter surface.
- For Rerun: inspect Cargo layer (rerun-core, rerun-sdk, rerun-viewer), view registry and blueprint layers; confirm the temporal store is not a canonical table.
- For rsplot: verify precision semantics, dirty-update model and wgpu/egui interop at the pinned revision.
- For GPUI Component: verify repo redirects and GPU interoperability; verify license per crate.
- For JASP/jamovi: inspect license texts and any file-level exceptions before any code reuse.
- For NIST Dataplot: inspect file-level rights for code vs. data/figures.
- For Arrow/Polars/DataFusion: inspect version compatibility matrix, copy counts, IPC format versions, and feature flags.

## Commands and environments

- Commands run this session: read-only inspection of the planning repository (`ls`, `cat`, `git log`). No upstream fetch, clone, cargo, or registry command was run.
- Environment: offline sandbox, 2026-11-25, Rust/cargo not exercised.

## Results and raw artifacts

**No upstream source was fetched or inspected; therefore there are no raw artifacts to report.** The only raw evidence is this repository's own planning documents (UPSTREAM_REUSE.md, LICENSING.md, ARCHITECTURE.md, MASTER_PLAN.md, research/WORKSTREAMS.md, research/SOURCES.md, research/workstreams.json, feature-registry/features.csv), which state that candidates are "prior investigation" and not verified compatibility findings.

## Alternatives and tradeoffs

- Adopt vs adapt vs study vs reject:
  - **Adopt** ready-made crates only when boundary is clean, license verified, and maintenance plan exists (Arrow for canonical buffers is a leading proposal).
  - **Adapt** narrowly (e.g., rsplot plot-model pattern, Densa grid pattern) when coupling is manageable and GPL-compatible.
  - **Study** for UX/architecture patterns (e.g., Rerun's view registry, JASP reactive UX) when code reuse is blocked by licensing.
  - **Reject** GPL-incompatible or unlicensed code; do not copy.
- For query engine: do not select today; run R05 workload measurements before choosing DataFusion vs Polars.

## Failures and uncertainty

- No upstream license text, crate version, source file or dependency graph was inspected (offline). Do not make adoption claims until the pinning checklist is run.
- Candidate URLs may have moved ("repository names may move" per UPSTREAM_REUSE.md); must be re-verified at pinned revisions.
- No candidate is marked `independently_verified`; the strongest label used is `documented` (repo planning docs).
- NIST Dataplot data/figure rights are unknown and are a file-level, not license-level, question.

## Risk / maintenance

- Dependency abandonment: pin revisions, isolate behind adapter crates, keep upstream contribution path open.
- Copyleft incompatibility: no adoption until license text verified; no copying GPL-incompatible code; treat JASP/jamovi as study-only until license audit completes.
- UI coupling: Octa Glow, Densa UI toolkit, Rerun GPU, GPUI desktop — keep out of analysis/dataset crates per ARCHITECTURE.md layering.
- Provenance debt: record SBOM/notices before any release.

## Recommended decision and proposed ADR

**Do not adopt any candidate in this session.** Recommended ADR: "R03 — Upstream reuse policy", proposal only (requires owner approval), recording:

- Arrow as canonical buffer (leading proposal, pending R05 measurements).
- rsplot as plot-model candidate (pending precision/license verification).
- DataFusion/Polars pending R05 workload measurement; not selected here.
- JASP/jamovi: study-only until license text verified.
- Rerun: study-only; temporal store is not canonical table.
- Octa: study/adapt-narrowly; Glow coupling out of canonical layers.
- Densa: study/adapt-narrowly (grid/views); maturity unverified.
- GPUI Component: study/defer; repo redirects unverified.
- NIST Dataplot: study/reference-only; file-level rights unverified.

Proposed ADR requires owner approval before any production dependency is added.

## Follow-up tasks

Allowed path: `research/results/R03/`. Blocked/deferred items to complete online before any adoption:

1. Pin exact commits for Octa, Densa, Rerun, rsplot, GPUI Component, JASP, jamovi, NIST Dataplot, Arrow, Polars, DataFusion.
2. Fetch license texts, NOTICE files, file-level SPDX headers, asset manifests.
3. Run `cargo metadata`/`cargo tree` per crate; record dependency graph.
4. Compare versions/compatibility matrix (Arrow vs Polars vs DataFusion).
5. Record adopt/adapt/study/reject per candidate with explicit owner approval.
6. File-level license audit for NIST Dataplot code vs data/figures.
7. File an owner-approved ADR for any production dependency.

## Revision-pinning checklist (exact, all blocked/deferred)

- [ ] Fetch exact upstream repository tarball/git archive at pinned commit for each candidate.
- [ ] Record commit SHA, tag, or release version; record fetch date.
- [ ] Inspect `LICENSE`/`NOTICE`/`COPYING*`, file-level SPDX headers, third-party asset terms.
- [ ] Record crate names and versions from `Cargo.toml`/`Cargo.lock`.
- [ ] Record exact dependency graph via `cargo metadata`/`cargo tree`.
- [ ] Record exact file paths to be adapted/copied.
- [ ] Record distribution plan, SBOM entry and notice locations.
- [ ] Confirm license compatibility per LICENSING.md with owner approval recorded.
