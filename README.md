# LEAP — Linked Exploratory Analysis & Plotting

**Status:** 1.0.0 (Stable) · **License:** [GPL-3.0-or-later](LICENSE) · **Platforms:** Windows x86-64, Linux x86-64, macOS arm64 (see `PACKAGING.md`)

LEAP is a free, open-source, Rust-first, native statistical workbench for interactive data exploration, regression, DOE, quality engineering and reliability. Built for ordinary workstations, it runs **100% offline** — no accounts, no cloud services, no telemetry, no external API calls.

## Highlights

- **Linked exploration:** virtual grid with sort/filter/edit/undo, linked scatter/histogram brushing, and linked selection scope across views.
- **Statistics:** OLS/QR regression with SEs and residual diagnostics, t-tests, nonparametric tests, ANOVA, GLM, PCA, distributions, contingency tables, survival/reliability.
- **DOE & Quality:** factorial/fractional/PB/CCD/BB/optimal designs, RSM fits, SPC (x̄-R/x̄-S/I-MR/p/np/c/u), capability (Cp/Cpk/Pp/Ppk/Cpm/PPM), crossed Gage R&R.
- **Reliability:** Kaplan–Meier, censored Weibull, log-rank/breslow/Nelson-Aalen tests, Cox PH, life-test (MLE + B10/B50), Arrhenius/Inverse-Power-Law acceleration models.
- **Desktop & CLI parity:** identical results in `leap-desktop` and the `leap` CLI; SVG export; SQLite-backed project persistence.

## Quickstart

```bash
# Build and run the desktop app (offline, locked)
cargo build --release --offline --locked
./target/release/leap-desktop --demo

# Inspect the CLI
./target/release/leap --help
```

`leap-desktop --demo` loads a built-in engineering demo dataset so you can explore the linked grid, plots, selection and status panels immediately — no data file required.

## Offline & scientific-rigor guarantees

- Every build step honors `--offline --locked`; runtime makes zero network requests.
- Numerical correctness is a release gate, not a best effort: all shipped methods are verified against **NIST StRD certified fixtures (11/11 checksums and results OK)** plus G4/G5 reference validation evidence (see `VALIDATION_STRATEGY.md` and `research/results/R07/`).
- Statistical methods carry documented estimands, assumptions, algorithms, tolerances and limitations; failed validation keeps features experimental rather than silently shipping wrong numbers.

## Documentation

- [LICENSE](LICENSE) — GPL-3.0-or-later full text
- [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) — third-party attribution and license texts
- [CHANGELOG.md](CHANGELOG.md) — 1.0.0 milestone history (G0–G6)
- [docs/](docs/) — build and release documentation (see `docs/REPRODUCIBLE_BUILD.md` for the exact offline reproducible build recipe)
- [MASTER_PLAN.md](MASTER_PLAN.md) — gates, sequencing, definition of done
- [ARCHITECTURE.md](ARCHITECTURE.md) — crate boundaries and dependency rules
- [ROADMAP.md](ROADMAP.md) — milestones and exit gates

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). GPL-3.0-or-later; contributions are made under the same license.
