![LEAP — Linked Exploratory Analysis & Plotting](assets/leap-banner.png){.screenshot}

# LEAP — Linked Exploratory Analysis & Plotting

LEAP is a free, open-source, **100% offline** native statistical engineering workbench built in Rust. It pairs a desktop application (`leap-desktop`) and a scriptable CLI (`leap`) with the same validated analysis engine, so every number comes from the same code path — no mockups, no network calls, no accounts.

=== "Classic Workbench (light)"
![Classic Workbench with the demo dataset loaded](assets/screenshots/01_classic_light.png){.screenshot}

=== "Classic Workbench (dark)"
![Classic Workbench in dark theme](assets/screenshots/02_classic_dark.png){.screenshot}

=== "Modern Docked layout"
![Modern Docked profile](assets/screenshots/03_modern_docked.png){.screenshot}

=== "Tiled reports with linked brushing"
![Tiled reports with linked brushing](assets/screenshots/06_tiled_reports_brushing.png){.screenshot}

=== "Graph Builder scatter with smooth layer"
![Graph Builder scatter with smooth layer](assets/screenshots/12_graph_builder_scatter_smooth.png){.screenshot}

## Why LEAP

- **Your data stays local.** Nothing leaves the machine. No cloud, no telemetry, no external API calls.
- **Results you can defend.** Every shipped method is validated against reference results and predeclared tolerances before release (NIST StRD certified fixtures pass 11/11).
- **One workflow, linked views.** Select rows in the grid and every plot, statistic and report follows the same selection.
- **No lock-in.** GPL-3.0-or-later source, reproducible offline builds, and SQLite projects plus CSV/Parquet data readable with other tools.

## What you get

=== "Linked exploration"
Virtual grid with sort/filter/edit/undo, linked scatter/histogram brushing, and a shared selection scope across views.

=== "Statistics"
OLS/QR regression with standard errors and residual diagnostics, t-tests, nonparametric tests, ANOVA, GLM, PCA, distribution fitting, contingency tables and a prediction profiler.

=== "DOE & Quality"
Full/fractional factorial, Plackett–Burman, central composite and Box–Behnken designs, response surface fits, SPC charts (x̄-R, x̄-S, I-MR, p, np, c, u), capability analysis (Cp/Cpk/Pp/Ppk/Cpm/PPM) and crossed Gage R&R.

=== "Reliability"
Kaplan–Meier, censored Weibull, log-rank/Breslow/Nelson–Aalen tests, Cox PH, life-test MLE with B10/B50, and Arrhenius / Inverse Power Law acceleration models.

## Quick start

Build offline against the committed lockfile (Rust 1.98.0), then launch the built-in demo:

```bash
cargo build --release --offline --locked
./target/release/leap-desktop --demo
```

The `--demo` flag opens a deterministic 48-row engineering dataset — no data file required. The CLI exposes the same analyses for scripting and audit:

```bash
./target/release/leap --help
```

See [Installation & Builds](getting-started/installation.md) and the [5-Minute Quick Start](getting-started/quickstart.md) to get going.

## Documentation

- [Installation & Builds](getting-started/installation.md) — toolchain, offline build, release artifacts
- [5-Minute Quick Start](getting-started/quickstart.md) — from a clean checkout to first analysis
- [Migrating Workflows](getting-started/migration.md) — workflow equivalence for engineers coming from commercial desktop packages and spreadsheets
- [CLI Reference](cli/reference.md) — every subcommand and flag
- [Architecture & Offline Security](reference/architecture-security.md) — crate boundaries and offline guarantees

## License

[GPL-3.0-or-later](https://github.com/shanedertrain/leap/blob/main/LICENSE). See [THIRD_PARTY_NOTICES.md](https://github.com/shanedertrain/leap/blob/main/THIRD_PARTY_NOTICES.md) for attribution and license texts.
