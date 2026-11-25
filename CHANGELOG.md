# Changelog

All notable changes to LEAP are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/); this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] — Stable 1.0 Release (2026-11-25)

First stable release of LEAP — Linked Exploratory Analysis & Plotting, an offline, native Rust statistical application. Licensed GPL-3.0-or-later.

### G6 — Stable Release hardening
- Release hardening: verbatim GPL-3.0-or-later license text added; release pipeline and documentation prepared (reproducible build recipe, changelog, stable README).
- Exact leap-stats parity for Log-Rank & Gage R&R; System/Light/Dark/HighContrast theme modes with theme-aware grid.

### G5 — Engineering Beta (DOE / Quality / Reliability)
- Classical and optimal DOE subset, SPC phase I/II, capability, crossed Gage R&R, survival/reliability subset, profiler.
- Cross-platform and independent statistical review evidence; G5 acceptance.

### G4 — Core Statistics & Classic Workbench Alpha
- P0 feature-registry subset: linked charts, data transforms/formulas, distributions and inference, ANOVA, graph builder, workflows/reports.
- NIST StRD reference validation: 11/11 certified fixtures verified (checksums pass); faer/statrs results independently verified.

### G3 — Offline Vertical Slice
- CSV/Parquet import, edit/sort/filter, linked scatter/histogram, OLS fit on selected subsets, profiler, SQLite persistence, CLI (`leap`) and desktop (`leap-desktop`) with identical results, offline packaging.

### G2 — Architecture
- Approved ADRs (0001–0005), pinned schema contracts, Cargo layering, CI skeleton, validation harness.

### G1 — Research
- R01–R12 evidence reports: feature audit, upstream/license audit, validation framework, benchmark protocol, numerical prototypes (NIST StRD ingested and verified 11/11).

### G0 — Charter
- Project charter: free, open-source, Rust-first, offline, standalone native statistical application; GPL-3.0-or-later (pending final legal sign-off); owner and repository identified.

## [Unreleased]
