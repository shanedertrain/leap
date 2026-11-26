# LEAP 1.0 Support Matrix

**License:** GPL-3.0-or-later · **Status:** G5 engineering beta / G6 release
governance documentation. This document is grounded in the test suites listed
below, not in marketing claims. Anything marked "target" is planned, not
verified.

## 1. Platform support

| Platform | Status | Evidence |
|---|---|---|
| Linux — X11 | **Verified (headless)** | Native desktop via `eframe` with `glow` + `x11` + `wayland` features; headless G3/G4/G5 app test suites run and pass (`cargo test -p leap-app`: 14 vertical_slice_g3 + 8 alpha_g4 + 6 beta_g5 + 9 g5_parity, plus 98 lib tests). GUI is exercised headlessly; on-hardware desktop rendering is not independently re-verified in this document. |
| Linux — Wayland | **Target** | `wayland` feature enabled in the `eframe` build; no on-hardware Wayland session test is recorded in this document. |
| Windows | **Cross-platform target** | `eframe` supports Windows; not independently verified on Windows hardware in this release cycle. No Windows installer is signed or published in this release. |
| macOS | **Cross-platform target** | `eframe` supports macOS (including Apple Silicon as an engineering-profile target); not independently verified on macOS hardware in this release cycle. |

Do not treat Windows/macOS as verified until an installer-level, on-hardware
check is recorded. The workspace is cross-platform *by design* (`eframe`,
`arrow`, `parquet`, `rusqlite` bundled, no CUDA/GPU requirement) but only
Linux has been exercised.

## 2. Toolchain

| Item | Value |
|---|---|
| Rust edition | 2024 |
| MSRV | `1.98.0` (per R02/R04/R07/R11 research reports and `rustc 1.98.0` observed in the offline sandbox) |
| Build | `cargo build --workspace` (offline; crates pre-cached) |
| Test | `cargo test --workspace` (offline, deterministic) |
| Network | **Zero-network guarantee**: no core feature performs network I/O at runtime; no telemetry, no accounts, no cloud dependencies. Optional add-ons (if any) must be labeled with their offline requirement. |

## 3. Graphics support

| Item | Status |
|---|---|
| Native window | `eframe`/`egui` 0.31, glow renderer, native desktop (Linux X11/Wayland). |
| SVG export | `leap-plot` SVG backend (plotters `svg_backend`); `vertical_slice_g3::export_svg_figure_renders` and `alpha_g4::graph_builder_svg_export_renders` verify rendering. |
| PNG | Raster export via `png` crate (`leap-app`); used by headless render checks. |
| Plot grammar | Shared versioned `PlotSpec` (layers, scales, scope, selection_contract, precision, export); same spec drives on-screen and publication export. |

## 4. Validated method matrix

Tests were run on the current workspace tip (`cargo test -p leap-stats` and
`cargo test -p leap-app` — all passing). Every method below is tied to its
exact fixture/test suite.

### G3 — Vertical slice (OLS + profiler + persistence)

| Method / capability | Test suite |
|---|---|
| CSV/Parquet import, edit/sort/filter, undo/redo, linked plots, OLS fit + profiler, SVG export, save/reopen, crash-safe recovery | `crates/leap-app/tests/vertical_slice_g3.rs` (14 tests); `crates/leap-cli/tests/cli.rs` |
| OLS coefficients / statistics vs NIST StRD fixtures | `crates/leap-stats/tests/nist_certification.rs` (5 OLS fixtures: Norris, Pontius, Longley, Filip, Wampler1) |

### G4 — Core statistics & exploration alpha

| Method | Test suite |
|---|---|
| One-sample / two-sample (pooled, Welch) / paired t-tests, known two-sided p-value | `g4_validation.rs` (`ttest_*`) |
| Mann-Whitney U, Wilcoxon signed-rank, Kruskal-Wallis, Spearman (with ties), Kendall tau-b (with ties) | `g4_validation.rs` (`mann_whitney_closed_form`, `wilcoxon_closed_form`, `kruskal_wallis_closed_form`, `spearman_with_ties_closed_form`, `kendall_tau_b_with_ties_closed_form`) |
| Fisher's exact (Lady Tasting Tea), chi-square, G-squared, odds ratio + Haldane | `g4_validation.rs` (`fisher_exact_lady_tasting_tea`, `chi_square_lady_tasting_tea_closed_form`, `g2_lady_tasting_tea_closed_form`, `odds_ratio_lady_tasting_tea_closed_form`, `odds_ratio_zero_cell_haldane`) |
| Logistic GLM, Poisson GLM (recovery + deviance) | `g4_validation.rs` (`logistic_glm_recovery_and_deviance`, `poisson_glm_recovery_and_deviance`) |
| PCA (orthogonality, known eigenvalues), k-means++ | `g4_validation.rs` (`pca_*`, `kmeanspp_recovers_two_blobs`) |
| Method-of-moments normal / lognormal / exponential / Weibull fits, Anderson-Darling normality (small + skew reject + known statistic), AIC consistency | `g4_validation.rs` (`mme_*`, `anderson_darling_*`, `distribution_aic_consistency`) |
| Descriptives (mean / SD / lag-1) vs NIST StRD | `nist_certification.rs` (Pidigits, Michelso, NumAcc1, NumAcc4) |

### G5 — Engineering beta

| Method | Test suite |
|---|---|
| Full / fractional factorial (2^k, 2^(k-p)), Plackett-Burman, CCD rotatable alpha & geometry | `g5_engineering_validation.rs` (`full_factorial_orthogonality_2k_3`, `fractional_factorial_resolution_iv_2_4_minus_1`, `plackett_burman_n_12_orthogonality`, `ccd_rotatable_alpha_and_geometry`) |
| Quadratic stationary point (exact recovery), D-optimal design vs random (efficiency ordering) | `g5_engineering_validation.rs` (`quadratic_stationary_point_exact_recovery`, `d_optimal_design_beats_random_design`) |
| Derringer-Suich composite desirability & optimization | `g5_engineering_validation.rs` (`derringer_suich_composite_exact_and_optimizer_convergence`) |
| Xbar-R / Xbar-S / I-MR / P-C-U charts (closed form) | `g5_engineering_validation.rs` (`xbar_r_chart_closed_form`, `xbar_s_chart_closed_form`, `i_mr_chart_closed_form`, `p_c_u_charts_closed_form`) |
| Nelson rules (all triggers) | `g5_engineering_validation.rs` (`nelson_rules_all_trigger`) |
| Capability indices (within-subgroup Cp/Cpk/Ppk, non-normal) and PPM | `g5_engineering_validation.rs` (`capability_closed_form_indices`, `ppm_expected_closed_form`) |
| Gage R&R — crossed and nested (variance components, closed form) | `g5_engineering_validation.rs` (`crossed_gage_rr_variance_components_closed_form`, `nested_gage_rr_variance_components_closed_form`) |
| Kaplan-Meier (steps + Greenwood SE) | `g5_engineering_validation.rs` (`kaplan_meier_step_values_and_greenwood_se`) |
| Log-rank exact chi-square | `g5_engineering_validation.rs` (`log_rank_exact_chi_square_2_groups`) |
| Weibull / lognormal / exponential MLE (right/interval censoring) | `g5_engineering_validation.rs` (`weibull_mle_recovery_right_censored`, `lognormal_mle_recovery_interval_censored`, `exponential_mle_recovery_right_and_interval_censored`) |
| Cox PH hazard-ratio recovery | `g5_engineering_validation.rs` (`cox_ph_hazard_ratio_recovery`) |
| Arrhenius Ea recovery | `g5_engineering_validation.rs` (`arrhenius_ea_recovery`) |
| Panel-vs-core parity: SPC / capability / Gage R&R / KM / log-rank / lifetest / Cox | `crates/leap-app/tests/g5_parity.rs` (9 tests) |

### ANOVA (G3/G4)

| Method | Test suite |
|---|---|
| ANOVA F / R² / residual SD vs NIST StRD | `nist_certification.rs` (`anova`: sirstv, smls01) |

### GUI app workflow tests

| Suites | Tests |
|---|---|
| `crates/leap-app/tests/vertical_slice_g3.rs` | 14 (G3) |
| `crates/leap-app/tests/alpha_g4.rs` | 8 (G4 alpha: launch dialogs, report tree, formula column, graph builder, workspace profiles) |
| `crates/leap-app/tests/beta_g5.rs` | 6 (G5 beta: DOE/Quality/Reliability workbench panels, headless renders, menu dispatch) |
| `crates/leap-app/tests/g5_parity.rs` | 9 (G5 panel ↔ `leap-stats` parity) |

## 5. Known gaps (honest)

- Windows/macOS runtime and installer claims are **targets**, not verified.
- Packaging, code signing and installer-level verification are **not** part of
  this release-candidate document; see `PACKAGING.md` and `ROADMAP.md`.
- Statistical methods in `features.csv` that are not yet implemented/validated
  are not claimed here. Treat the registry (`feature-registry/features.csv`)
  as the authoritative inventory; it is not a release-status ledger.
