<p align="center">
  <img src="docs/assets/leap-banner.png" alt="LEAP — Linked Exploratory Analysis & Plotting" width="100%" />
</p>

# LEAP — Linked Exploratory Analysis & Plotting

**Status:** 1.0.0 (stable) · **License:** [GPL-3.0-or-later](LICENSE) ·
**Docs:** [shanedertrain.github.io/leap](https://shanedertrain.github.io/leap/) ·
**Target platforms:** Linux x86-64, Windows x86-64, macOS arm64 (see
`PACKAGING.md`)

LEAP is a free, open-source, Rust-first, native statistical workbench for
engineers and analysts who need dependable numbers without giving up their data.
It runs **100% offline** on an ordinary workstation: no accounts, no cloud, no
telemetry, no external API calls.

## Why LEAP

- **Your data stays local.** Nothing leaves the machine, ever.
- **Results you can defend.** Every shipped method is validated against
  reference results and predeclared numerical tolerances before release, and
  the desktop app and CLI return identical results.
- **One workflow, linked views.** Select rows in the grid and every plot,
  statistic and report follows the same selection.
- **No lock-in.** GPL-3.0-or-later source, reproducible offline builds, and
  SQLite projects plus CSV/Parquet data you can read with other tools.

## Feature highlights

- **Linked exploration:** virtual grid with sort/filter/edit/undo, linked
  scatter/histogram brushing, and a shared selection scope across views.
- **Statistics:** OLS/QR regression with standard errors and residual
  diagnostics, t-tests, nonparametric tests, ANOVA, GLM, PCA, distribution
  fitting, contingency tables, and a prediction profiler.
- **DOE and quality:** full/fractional factorial, Plackett–Burman, central
  composite, Box–Behnken and optimal designs; RSM fits; SPC charts
  (x̄-R, x̄-S, I-MR, p, np, c, u); capability analysis
  (Cp/Cpk/Pp/Ppk/Cpm/PPM); crossed Gage R&R.
- **Reliability:** Kaplan–Meier, censored Weibull, log-rank/Breslow/Nelson–Aalen
  tests, Cox PH, life-test MLE with B10/B50, and Arrhenius /
  Inverse-Power-Law acceleration models.
- **Desktop and CLI parity:** the same engine behind `leap-desktop` and the
  `leap` CLI, SVG export, and SQLite-backed project persistence.

## Quickstart

Build offline against the committed lockfile (Rust 1.98.0), then launch the
built-in demo:

```bash
cargo build --release --offline --locked

# Desktop app with the built-in engineering demo dataset
./target/release/leap-desktop --demo

# Command-line interface
./target/release/leap --help
```

`leap-desktop --demo` opens a deterministic 48-row engineering dataset so you
can explore linked grids, plots, selection and status panels immediately — no
data file required. The CLI exposes the same analyses for scripting and audit
(`leap --help` lists every subcommand). Once installed system-wide, the entry
points are simply `leap-desktop --demo` and `leap --help`.

The full offline build, test, license-audit and packaging recipe is in
[docs/REPRODUCIBLE_BUILD.md](docs/REPRODUCIBLE_BUILD.md).

## Offline and scientific-rigor guarantees

- **Offline by construction:** builds use `--offline --locked`, and the shipped
  application makes zero network requests at runtime.
- **Validated numerics:** NIST StRD certified fixtures pass **11/11** (checksums
  and certified results), with G4/G5 reference-validation evidence for the
  statistics, DOE, quality and reliability methods. See
  [VALIDATION_STRATEGY.md](VALIDATION_STRATEGY.md) and `research/results/R07/`.
- **Documented methods:** each method records its estimand, assumptions,
  algorithm, tolerances and limitations. A method that fails validation stays
  experimental rather than silently shipping wrong numbers.
- **Reproducible releases:** committed lockfile, pinned Rust 1.98.0 toolchain,
  artifact checksums, and the corresponding source archive.

## Documentation

- [LICENSE](LICENSE) — full GPL-3.0-or-later text
- [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) — third-party attribution and
  license texts
- [CHANGELOG.md](CHANGELOG.md) — 1.0.0 release history (G0–G6)
- [docs/](docs/) — build, release and reproducible-build documentation
- [MASTER_PLAN.md](MASTER_PLAN.md) — gates, sequencing and definition of done
- [ARCHITECTURE.md](ARCHITECTURE.md) — crate boundaries and dependency rules
- [ROADMAP.md](ROADMAP.md) — milestones and exit gates
- [SECURITY.md](SECURITY.md) — threat model and vulnerability reporting

## Contributing

Contributions are welcome under GPL-3.0-or-later. See
[CONTRIBUTING.md](CONTRIBUTING.md) for the development workflow, test and
validation expectations, and license/provenance rules.
