# Changelog

All notable changes to LEAP — Linked Exploratory Analysis & Plotting are
documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.3.0] — In-App Self-Updater & Changelog Viewer (2026-11-27)

Feature release adding a cryptographically verified in-app updater, multi-version
changelog viewer, and `leap update` CLI subcommand so users stay up to date with
zero manual archive wrangling.

### In-App Updater & Cryptographic Verification (`leap-updater`)

- **Shared Updater Engine (`crates/leap-updater`):** queries GitHub Releases over
  pure-Rust `ureq` (`rustls` + `webpki-roots`, no host `libssl` dependency),
  compares SemVer, and aggregates changelogs newest-first across all intermediate
  versions when jumping multiple releases.
- **RFC 4880 Ed25519 + SHA-256 Verification:** verifies `SHA256SUMS.txt.asc`
  directly against LEAP's embedded release signing public key
  (`2E42CC548906C94F307308D08B08FF00398163AE`) and stream-verifies archive
  SHA-256 digests before extracting or touching any installed binary.
- **Safe Cross-Platform Atomic Swap:** Zip-Slip-safe `.tar.gz`/`.zip` extraction,
  writable-directory probing with automatic browser fallback for read-only system
  installs, atomic binary swap with `.bak`/`.old` rollback (Linux, macOS, macOS
  `LEAP.app`, and Windows), stale backup cleanup on startup, and relaunch with
  `--just-updated-from`.
- **Persistent Preferences:** stores `auto_check`, 24-hour cooldown,
  `Remind Me Later` snooze, `Skip This Version`, and `last_seen_version` in the
  user's platform config directory (`updater.json`).

### Desktop UI & CLI (`leap-app`, `leap-cli`)

- **Desktop Prompts & What's New:** automatic non-blocking startup check (24h
  cooldown, silent when offline, opt-out under **Help → Check for Updates
  Automatically**, disabled in headless/harness runs), clickable top-bar
  `Update vX.Y.Z` badge, detachable **Update Available** and **What's New**
  windows with Markdown changelog rendering, download/verify progress bar, and
  unsaved-edits restart confirmation.
- **CLI Subcommand (`leap update`):** added `leap update --check [--json]` and
  `leap update [--yes] [--prerelease]` for terminal update checks, changelog
  inspection, and verified self-updates.

## [1.2.0] — 10M-Row Columnar Engine, GPU Plotting & Detachable Native Windows (2026-11-27)

Performance and multi-monitor release enabling 10-million-row interactive
analysis with low RAM overhead, persistent OpenGL GPU scatter plotting,
detachable native OS child windows, and a reusable scale benchmark suite — with
zero new external crates and full offline/locked compliance.

### Zero-Copy Columnar Storage & Compact Row States

- **Streaming 2-Pass CSV & Direct Parquet Import (`leap-data`):** replaced full-file
  string materialization with a streaming `ByteRecord` 2-pass typed importer and
  eliminated the Parquet-to-temp-CSV bridge in `leap-app` (`import_file` and
  `.leap` project save now read/write Arrow batches directly).
- **Zero-Copy `ColumnarTable` & O(1) Delta Undo (`leap-data`, `leap-app`):**
  replaced duplicated row-major `Vec<Vec<CellValue>>` copies across `LeapApp`,
  `Grid`, `Plots`, `Sidebar`, and `StateSnapshot` with an `Arc`-shared
  Arrow-backed `ColumnarTable`, sparse O(1) cell-edit overlay, and delta
  undo/redo (`~820 MB` resident table at 10M × 10 columns; `4.87 µs` cell edit).
- **Bitset Row States (`leap-core`):** added `CompactRowStates` storing
  `selected`/`excluded`/`hidden`/`labeled` in `u64` bitsets (`0.5 B/row` =
  `4.77 MB` at 10M rows) with `POPCNT` aggregates and O(N/64) bulk operations.
- **Typed Sort & Filter (`leap-data`):** eliminated `Vec<Key>` per-row enum
  allocations in `query.rs` (`14.1 ms` filter at 10M rows).

### GPU-Driven Plotting, LOD & Fast Dense Export

- **Persistent-VBO OpenGL Scatter Renderer (`leap-app/src/gpu_plot.rs`):**
  native `eframe::egui_glow` / `glow` OpenGL 3.3 Core & GLES 3.0 point-sprite
  scatter canvas with `f64`-origin-relative `f32` vertex packing (`12 B/point`,
  `114.4 MB` VRAM for 10M points), one-time VBO upload (`65.1 ms` at 10M rows),
  immediate CPU staging buffer release, zero re-uploads during interactive
  pan/zoom (`231.1 FPS`, `4.37 ms` p50 at 10M rows), brush selection, and
  automatic headless CPU fallback.
- **M4 Line Decimation & 2D Density Rasterization (`leap-plot/src/lod.rs`):**
  pixel-envelope-preserving M4 decimation for dense line/smooth plots and O(N)
  2D pixel density aggregation for `>50k`-point PNG and compact embedded-raster
  SVG exports (`162.9 ms` PNG / `136.9 ms` SVG at 10M points).

### Detachable Native OS Child Windows

- **Multi-Viewport Child Windows (`leap-app`):** Report windows, Graph Builder,
  Engineering workbenches, and Launch/Summary/Formula/Export dialogs now render
  as native detachable OS windows (`ctx.show_viewport_immediate`) that can move
  freely across monitors, with a `Detach Child Windows (Native OS)` toggle,
  per-window `Dock` / `Pop Out` actions, and automatic embedded fallback in
  headless test environments.

### Reusable Scale Benchmark Suite

- **CLI & Desktop Benchmarking:** added `leap bench generate` / `leap bench run`,
  `leap-desktop --no-vsync`, `HarnessStep::BenchPlotFrames`, and
  `scripts/bench_scale.py` for repeatable 100k / 1M / 10M RAM, latency, and
  live GPU frame-rate measurements.

## [1.1.0] — Live MCP Control, Fullscreen Focus & Universal SVG/PNG Export (2026-11-26)

Feature release adding direct AI-agent control over a running `leap-desktop`
session, resizable child windows with fullscreen chart focus, and universal
vector/raster plot export — while keeping LEAP 100% offline with zero network
listeners.

### Live-Application Control MCP (Opt-In Local IPC)

- **Opt-In Desktop Control Channel:** `leap-desktop --enable-control-ipc` (and
  optional `--control-socket <PATH>`) opens a strictly local, owner-only
  control endpoint (Unix domain socket with `0600` permissions on Linux/macOS;
  per-user local mailbox on Windows) — off by default, zero TCP/HTTP ports.
- **Stdio MCP Server (`leap mcp`):** newline-delimited JSON-RPC 2.0 Model
  Context Protocol server bridging AI agents to a live `leap-desktop` instance
  with 16 tools: `leap_app_info`, `leap_list_windows`, `leap_open_dataset`,
  `leap_list_columns`, `leap_get_row_states`, `leap_set_row_states`,
  `leap_run_analysis`, `leap_configure_graph`, `leap_list_plots`,
  `leap_export_plot`, `leap_focus_window`, `leap_set_fullscreen`,
  `leap_set_window_bounds`, `leap_close_window`, `leap_save_workspace`, and
  `leap_open_workspace`.
- **Safety Guardrails:** explicit `overwrite: true` required before replacing
  existing exported images or workspaces, plus live status-bar indicator and
  documentation (`docs/guide/mcp-control.md`).

### Resizable Child Windows & Fullscreen Chart Focus

- **Resizable Floating Windows:** every floating report, Graph Builder, and
  tool window supports free edge/corner resizing with clamped bounds and
  `.leapw` workspace geometry persistence (`x`, `y`, `width`, `height`).
- **Window & Per-Chart Fullscreen Focus:** dedicated `Focus` / `Maximize`
  header controls, `F11` (window fullscreen) and `Ctrl+Shift+F` (per-chart
  fullscreen) shortcuts, and `Esc` restore across all reports, Graph Builder,
  and engineering panels (including new Bayesian posterior/MCMC trace plots).
- **Responsive Chart Layouts:** dynamic plot height and aspect adaptation inside
  resized and fullscreen containers, with zero clipped legends or collapsed axes.

### Universal Deterministic SVG & Pure-Rust PNG Export

- **Plot Export Engine (`leap-plot`):** deterministic SVG export and pure-Rust
  rasterizer supporting `1x`–`4x` HiDPI PNG output (`png` crate; zero system
  image/browser dependencies) across all 22 chart families — scatter,
  histogram, box, violin, heatmap, bar, line, contour, smoothers, grouped &
  faceted Graph Builder plots, OLS/ANOVA/GLM/PCA diagnostics, DOE, SPC,
  capability, Gage R&R, reliability/survival, time series/FFT, and Bayesian
  plots.
- **Unified Export Dialog & CLI:** one-click `Export...` button in every chart
  header and fullscreen overlay (format SVG/PNG, width/height presets, 1x–4x
  scale, transparent background, theme match or publication-white override),
  plus `leap graph-image` CLI subcommand for headless SVG/PNG rendering.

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
