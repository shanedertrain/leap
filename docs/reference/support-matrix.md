# LEAP Support Matrix & Limitations

Synthesized from `docs/SUPPORT_MATRIX.md` and `docs/LIMITATIONS.md`. Grounded
in the test suites listed below, not in marketing claims. Anything marked
"target" is planned, not verified.

**License:** GPL-3.0-or-later · **Status:** G5 engineering beta / G6 release-governance documentation.

## 1. Platform support

| Platform | Status | Evidence |
|---|---|---|
| Linux — X11 | **Verified (headless)** | Native desktop via `eframe` with `glow` + `x11` + `wayland` features; headless G3/G4/G5 app test suites pass (`cargo test -p leap-app`: 14 vertical_slice_g3 + 8 alpha_g4 + 6 beta_g5 + 9 g5_parity, plus 98 lib tests). Verified headless; on-hardware desktop rendering is not independently re-verified here. |
| Linux — Wayland | **Target** | `wayland` feature enabled in the `eframe` build; no on-hardware Wayland session test is recorded. |
| Windows | **Cross-platform target** | `eframe` supports Windows; not independently verified on Windows hardware. No signed installer is published in this cycle. |
| macOS | **Cross-platform target** | `eframe` supports macOS (incl. Apple Silicon as an engineering-profile target); not independently verified on macOS hardware. |

Do not treat Windows/macOS as verified until an installer-level, on-hardware
check is recorded. The workspace is cross-platform *by design* (`eframe`,
`arrow`, `parquet`, bundled `rusqlite`, no GPU/CUDA requirement) but only
Linux has been exercised.

## 2. Toolchain

| Item | Value |
|---|---|
| Rust edition | 2024 |
| MSRV | `1.98.0` (per research reports and observed `rustc 1.98.0` in the offline sandbox) |
| Build | `cargo build --workspace` (offline; crates pre-cached) |
| Test | `cargo test --workspace` (offline, deterministic) |
| Network | **Zero-network guarantee**: no core feature performs network I/O at runtime; no telemetry, no accounts, no cloud dependencies. |

## 3. Graphics support

| Item | Status |
|---|---|
| Native window | `eframe`/`egui` 0.31, glow renderer, native desktop (Linux X11/Wayland). |
| SVG export | `leap-plot` SVG backend (plotters `svg_backend`); verified by `vertical_slice_g3::export_svg_figure_renders` and `alpha_g4::graph_builder_svg_export_renders`. |
| PNG | Raster export via `png` crate (`leap-app`); used by headless render checks. |
| Plot grammar | Shared versioned `PlotSpec` (layers, scales, scope, selection_contract, precision, export); same spec drives on-screen and publication export. |

## 4. Validated method matrix

Tests were run on the current workspace tip (`cargo test -p leap-stats` and
`cargo test -p leap-app` — all passing). Every method is tied to its exact fixture/test suite.

### G3 — Vertical slice (OLS + profiler + persistence)

| Method | Test suite |
|---|---|
| CSV/Parquet import, edit/sort/filter, undo/redo, linked plots, OLS fit + profiler, SVG export, save/reopen, crash-safe recovery | `vertical_slice_g3.rs` (14); `crates/leap-cli/tests/cli.rs` |
| OLS coefficients/statistics vs NIST StRD | `nist_certification.rs` (Norris, Pontius, Longley, Filip, Wampler1) |

### G4 — Core statistics & exploration alpha

| Method | Test suite |
|---|---|
| One/two/paired t-tests, known two-sided p-value | `g4_validation.rs` (`ttest_*`) |
| Mann-Whitney U, Wilcoxon, Kruskal-Wallis, Spearman (ties), Kendall tau-b (ties) | `g4_validation.rs` (closed forms) |
| Fisher's exact (Lady Tasting Tea), chi-square, G-squared, odds ratio + Haldane | `g4_validation.rs` |
| Logistic / Poisson GLM recovery + deviance | `g4_validation.rs` |
| PCA (orthogonality, known eigenvalues), k-means++ | `g4_validation.rs` |
| Method-of-moments normal/lognormal/exponential/Weibull fits, Anderson-Darling, AIC consistency | `g4_validation.rs` |
| Descriptives vs NIST StRD | `nist_certification.rs` (Pidigits, Michelso, NumAcc1, NumAcc4) |

### G5 — Engineering beta

| Method | Test suite |
|---|---|
| Full/fractional factorial, Plackett-Burman, CCD rotatable alpha & geometry | `g5_engineering_validation.rs` |
| Quadratic stationary point (exact recovery), D-optimal vs random | `g5_engineering_validation.rs` |
| Derringer-Suich composite desirability | `g5_engineering_validation.rs` |
| Xbar-R / Xbar-S / I-MR / P-C-U charts | `g5_engineering_validation.rs` |
| Nelson rules (all triggers) | `g5_engineering_validation.rs` |
| Capability indices (within, non-normal) and PPM | `g5_engineering_validation.rs` |
| Gage R&R crossed and nested (closed form) | `g5_engineering_validation.rs` |
| Kaplan-Meier (steps + Greenwood SE) | `g5_engineering_validation.rs` |
| Log-rank exact chi-square | `g5_engineering_validation.rs` |
| Weibull / lognormal / exponential MLE (right/interval censoring) | `g5_engineering_validation.rs` |
| Cox PH hazard-ratio recovery | `g5_engineering_validation.rs` |
| Arrhenius Ea recovery | `g5_engineering_validation.rs` |
| Panel-vs-core parity: SPC / capability / Gage R&R / KM / log-rank / lifetest / Cox | `g5_parity.rs` (9) |

### ANOVA (G3/G4) and GUI suites

| Suites | Tests |
|---|---|
| ANOVA F / R² / residual SD vs NIST StRD | `nist_certification.rs` (sirstv, smls01) |
| `vertical_slice_g3.rs` | 14 |
| `alpha_g4.rs` | 8 (launch dialogs, report tree, formula column, graph builder, workspace profiles) |
| `beta_g5.rs` | 6 (DOE/Quality/Reliability workbench panels, headless renders, menu dispatch) |
| `g5_parity.rs` | 9 (panel ↔ `leap-stats` parity) |

## 5. `.leapw` workspace support

- Workspace files (`.leapw`) use `format: "leap-workspace"`, `schema_version: 1`.
- Saved by the desktop app; opened by the desktop app (`--open`) and by
  `leap workspace inspect <file.leapw>`, which reports dataset kind/path,
  report count and platforms, graph-builder state, formula/script counts,
  row-state counts (selected/excluded/hidden/labeled) and the workspace
  profile. `.leap` projects (saved by `leap project save`) are a separate
  format (project directories), inspected by `leap project open`.
- Anything marked "target" is not verified.

## 6. Platform & scale notes (limitations)

- **Data scale (in-memory)**: LEAP is an in-memory dataset application at 1.0.
  Imported CSV/Parquet files are materialized in memory (`leap-data` via
  Arrow/parquet). No out-of-core / bounded-paging implementation ships at 1.0;
  datasets larger than RAM fail cleanly rather than silently analyzing a
  preview. See `PERFORMANCE_REQUIREMENTS.md` for the target profile (4 cores /
  8 GiB minimum, not a guaranteed ceiling).
- **Gage R&R**: 1.0 supports balanced crossed (Part × Operator × Replicate) and
  nested (Parts within Operators) ANOVA Gage R&R. Unbalanced cell counts are
  rejected at input validation — the estimator is not an unbalanced-design
  ANOVA. Attribute (nominal) agreement / kappa and bias/linearity/stability
  diagnostics are not implemented.
- **File formats**: no proprietary binary-format reading (convert upstream to
  CSV/Parquet first). CSV import is RFC-4180-ish with header inference; it
  rejects duplicate headers, ragged rows and empty files with explicit errors.
  No exotic encodings/locales beyond UTF-8. Parquet import requires a non-null
  `row_id` or assigns one by default.
- **Statistical methods (roadmap)**: mixed models, time-series/DSP, Bayesian
  models and a scripting-language plugin bridge are roadmap items, not 1.0
  features. Other known 1.0 gaps: DOE (no Latin hypercube / Taguchi /
  definitive screening / mixture / split-plot designs in 1.0; Box-Behnken is
  implemented in the panel but is not covered by the named closed-form
  certification suite — treat it as experimental-equivalent); reliability
  (no competing risks, no left truncation, no non-parametric Nelson-Aalen
  regression beyond the implemented log-rank / KM curves); multivariate (no
  latent-variable/SEM/factor-analytic models beyond PCA and k-means++);
  AI/MCP integration (not shipped); graph builder (scatter/line/histogram-class
  layers only).
- **Platforms**: Windows and macOS are eframe cross-platform targets, not
  verified on hardware in this release cycle. Installer-level packaging, code
  signing and release-channel verification are not done at 1.0.
- **Numerical conventions**: independent-validation tolerances are predeclared
  per ADR-0004 / `research/results/R07/tolerance_policy.json` and are not
  widened to make a failing implementation pass; documented exceptions are in
  the test files. Panel implementations may differ in last-decimal conventions
  from `leap-stats`; `g5_parity.rs` asserts agreement on the quantities that
  must match and documents intentional differences.

## 7. What this document is not

- Not a parity claim against other statistical packages. See the migration guide for workflow mapping and hard incompatibilities.
- Not a validated-release claim. Release status, installer-level verification
  and signing are owned by the G6 gate; this document is part of its evidence.
