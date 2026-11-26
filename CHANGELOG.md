# Changelog

All notable changes to LEAP — Linked Exploratory Analysis & Plotting are
documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] — Public 1.0.0 Release (2026-11-26)

First public release of **LEAP — Linked Exploratory Analysis & Plotting**: a
free, open-source, Rust-first, 100% offline native statistical engineering
workbench (`leap-desktop` + `leap` CLI), licensed **GPL-3.0-or-later**, with
GPG-signed release bundles, corresponding source archive, and comprehensive
documentation.

### Classic Workbench UI, Workspaces & Documentation

- **Classic Workbench & Modern Docked Profiles:** table-first 3-pane sidebar
  (Table/Scripts, Columns with vector modeling-type badges, Rows live state
  counts), virtualized Data Grid with 78px row-state gutter (`X`/`H`/`L` +
  excluded strikethrough), right-aligned numeric cells, clickable column header
  menus, multi-window floating reports (cascade & side-by-side tiling), and a
  dedicated floating Interactive Graph Builder (6 layers + Smoother, Color
  grouping, Wrap faceting, Hidden/Labeled row support).
- **Single-File `.leapw` Workspaces:** lightweight, Git-friendly JSON workspace
  files storing relative dataset references (zero data duplication) while
  restoring open reports, Graph Builder config, row states, formulas, scripts,
  engineering tab bindings, and themes — plus moved-folder portability, drift
  notices, Locate Missing Dataset recovery, and `leap workspace inspect`.
- **Keyboard-First Productivity:** Quick Search command palette (`Ctrl+,`),
  profile-aware Keyboard Shortcuts reference (`F1` / `Ctrl+/`), full row-state
  & table navigation hotkeys, and `Help → Documentation...`.
- **Comprehensive Documentation Site:** 29-page MkDocs Material site with
  GitHub Pages deployment and a deterministic 25-screenshot regeneration corpus
  (`scripts/docs/generate_screenshots.sh`).

### Advanced Modeling, Time Series / DSP, Bayesian & Plugins

- **Mixed Models & Repeated Measures:** linear mixed-effects models (REML/ML,
  ICC, BLUP, Satterthwaite df), repeated-measures ANOVA with Mauchly /
  Greenhouse–Geisser / Huynh–Feldt sphericity corrections, Tukey HSD, and
  Dunnett contrasts.
- **Time Series & DSP:** ACF/PACF, Ljung–Box, ADF stationarity tests, seasonal
  decomposition, Holt–Winters forecasting, ARIMA(p,d,q) with forecast intervals,
  pure-Rust Radix-2/Bluestein FFT, Welch PSD, STFT, THD/SNR, Butterworth
  zero-phase (`filtfilt`) IIR, Savitzky–Golay, FIR, Hilbert envelope, and step
  response.
- **Bayesian Inference:** conjugate Beta–Binomial, Gamma–Poisson, Normal–Normal,
  and Normal–Inverse-Gamma models with HDI/BF10/ROPE; multi-chain HMC/MH MCMC
  with split-R-hat, ESS, and WAIC; Bayesian A/B expected loss and Empirical
  Bayes shrinkage.
- **Sandboxed Plugins (ADR-0005):** default-deny plugin trust store with SHA-256
  digest pinning and isolated NDJSON subprocess host (`env_clear()`, timeout
  enforcement, output-byte cap).
- **CLI & Desktop:** 28 CLI subcommands (`inspect`, `fit-ols`, `export-svg`,
  `project`, `workspace`, `ttest`, `nonparametric`, `contingency`, `glm`, `pca`,
  `distribution`, `formula`, `graph-svg`, `doe`, `spc`, `capability`,
  `gage-rr`, `survival`, `lifetest`, `cox`, `alt`, `mixed`, `timeseries`,
  `arima`, `fft`, `filter`, `bayes`, `plugin`) with full desktop parity.

### Release Hardening & Engineering Foundations (G1–G6)

- Verbatim GNU GPL-3.0-or-later license text, third-party notice audit, and the
  reproducible offline build/source-delivery recipe.
- Release packaging scripts with artifact checksums and corresponding-source
  archive.
- Exact `leap-stats` parity for Log-Rank and Gage R&R between the desktop app
  and CLI; System/Light/Dark/HighContrast theme modes with a theme-aware grid.
- Stable README and 1.0 documentation set.

### G5 — Engineering Beta: DOE / Quality / Reliability

- DOE: full/fractional factorial, Plackett–Burman, central composite,
  Box–Behnken and optimal designs; RSM quadratic fits and desirability.
- Quality: SPC phase I/II charts (x̄-R, x̄-S, I-MR, p, np, c, u) with Nelson
  rules; process capability (Cp/Cpk/Pp/Ppk/Cpm/PPM); crossed/nested Gage R&R.
- Reliability: Kaplan–Meier, censored Weibull MLE with B10/B50, log-rank /
  Breslow / Nelson–Aalen tests, Cox PH, and Arrhenius / Inverse-Power-Law
  acceleration models.
- Prediction profiler, independent statistical review evidence, and G5
  acceptance.

### G4 — Core Statistics & Classic Workbench Alpha

- P0 feature-registry subset: linked charts, data transforms and formulas,
  distributions and inference, ANOVA, graph builder, workflows and reports.
- NIST StRD reference validation: 11/11 certified fixtures verified with
  matching results; faer/statrs numerical results independently checked.

### G3 — Offline Vertical Slice

- CSV/Parquet import, grid edit/sort/filter with undo, linked
  scatter/histogram brushing, OLS fitting on selected row subsets, SQLite-backed
  project persistence.
- `leap` CLI and `leap-desktop` GUI producing identical results, SVG export,
  and offline packaging.

### G2 — Architecture

- Approved ADRs (0001–0005), pinned schema contracts, Cargo layering rules,
  CI skeleton, and validation harness.

### G1 — Research

- R01–R12 evidence reports: feature audit, upstream/license audit, validation
  framework, benchmark protocol, and numerical prototypes (NIST StRD ingested
  and verified 11/11).

### G0 — Charter

- Project charter: free, open-source, Rust-first, offline, standalone native
  statistical application; GPL-3.0-or-later; owner and repository identified.

## [Unreleased]
