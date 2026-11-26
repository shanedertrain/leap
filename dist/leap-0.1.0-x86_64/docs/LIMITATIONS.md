# LEAP 1.0 Limitations

Transparent, honest list of what 1.0 does not do. Each item is grounded in the
current codebase; nothing here is a promise about a future release.

## 1. Data scale (in-memory)

- LEAP is an **in-memory** dataset application at 1.0. Imported CSV/Parquet
  files are materialized in memory (`leap-data` via Arrow/parquet).
- No out-of-core / bounded-paging implementation is shipped at 1.0: datasets
  larger than RAM will fail cleanly rather than silently analyze a preview.
- See `PERFORMANCE_REQUIREMENTS.md` for the target profile (4 cores / 8 GiB
  minimum, not a guaranteed ceiling). Do not claim full-data analysis on a big
  file if only a preview was loaded.

## 2. Gage R&R

- 1.0 supports **balanced** crossed (Part × Operator × Replicate) and nested
  (Parts within Operators) ANOVA Gage R&R.
- Unbalanced cell counts are rejected at input validation — the estimator is
  not an unbalanced-design ANOVA and must not be presented as one.
- Attribute (nominal) agreement / kappa and bias / linearity / stability
  diagnostics are **not** implemented in 1.0.

## 3. File formats

- **No JSL execution.** `.jmp` and related JMP-proprietary binary formats are
  not readable. Convert to CSV/Parquet first.
- **No SAS7BDAT import.** No SAS `.sas7bdat` or `.xpt` reader is shipped. Convert
  upstream (e.g. via a SAS-compatible exporter) to CSV/Parquet first.
- CSV import is RFC-4180-ish with header inference; it rejects duplicate
  headers, ragged rows and empty files with explicit errors. No exotic
  encodings/locales beyond UTF-8. Parquet import requires a non-null
  `row_id` or assigns one by default.

## 4. Statistical methods (roadmap, not in 1.0)

G7 / post-1.0 expansion includes (see `ROADMAP.md` M9 and
`FEATURE_PARITY.md`):

- **Mixed models** (random effects) — not implemented.
- **Time series / DSP** (spectral analysis, anomaly inspection, multichannel
  time alignment) — not implemented.
- **Bayesian** models — not implemented.
- **Python/R plugin bridge** — not implemented; `PLUGIN_ARCHITECTURE.md`
  describes the target design, not a working bridge.

Other known 1.0 gaps (not every row of the feature registry is implemented):
- Design-of-experiments: no Latin hypercube / Taguchi / definitive screening /
  mixture / split-plot designs in 1.0. G5 ships classical full/fractional
  factorial, Plackett-Burman, CCD, D-optimal and RSM quadratics, plus a
  Box-Behnken variant in the DOE panel. Note: Box-Behnken is implemented in
  the panel but is not covered by the named closed-form certification suite
  (`g5_engineering_validation.rs`); treat it as experimental-equivalent.
- Reliability: no competing risks, no left/truncation censoring models, no
  non-parametric Nelson-Aalen regression beyond the implemented log-rank /
  KM / Kaplan-Meier-style curves.
- Multivariate: no latent-variable / SEM / factor-analytic models beyond PCA
  and k-means++.
- AI / MCP integration: not shipped.
- Graph Builder: scatter/line/histogram-class layers; advanced cartographic
  or statistical-plot layers are not claimed.

## 5. Platforms

- **Windows and macOS** are EFRAME cross-platform targets, not verified on
  hardware in this release cycle. Only Linux X11/Wayland has been exercised.
- Installer-level packaging, code signing and release-channel verification are
  not done at 1.0.

## 6. Numerical conventions

- Independent-validation tolerances are predeclared per ADR-0004 /
  `research/results/R07/tolerance_policy.json` and are **not** widened to make
  a failing implementation pass. Known documented exceptions are recorded in
  the test files (e.g. NumAcc4 SD tolerance).
- Panel implementations (`leap-app`) may differ in last-decimal conventions
  from the validated `leap-stats` implementations; `g5_parity.rs` asserts
  agreement on the quantities that must match and explicitly documents the
  intentional differences (e.g. in-module SPC constants).
- Statistical methods may be inspected and reproduced in CLI via `leap`
  subcommands, which execute the same `leap-stats` core as the GUI.

## 7. What this document is not

- Not a JMP parity claim. See `docs/MIGRATING_FROM_JMP.md` for workflow
  mapping and hard incompatibilities.
- Not a validated-release claim. Release status, installer-level verification
  and signing are owned by the G6 gate; this document is part of its evidence.
