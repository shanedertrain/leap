# R02 — Numerical ecosystem audit

Status: research (not a shipped decision). All claims are labeled `documented`, `source_inspected`, `prototype_tested`, or `independently_verified`. This environment has **no network access, no cargo, and no vendored crates**: every Rust crate claim below is `documented` (from project docs and public knowledge) and marked **needs online audit**; nothing is `source_inspected` or `independently_verified` for any Rust crate. Do not adopt any crate from this report alone.

## Question and scope

Per-method numerical provider decision (Rust crates vs Python/R provider vs own implementation) for the statistical engine. Scope: faer, statrs, Anofox, inferust, rs-stats, argmin, sprs, ndarray, nalgebra, RustFFT/realfft, survival/prom. Non-goals: DOE (R12), validation fixtures (R07), production integration.

## Candidate versions / links / licenses

All links below come from the project's own docs (TECHNOLOGY_SELECTION.md, UPSTREAM_REUSE.md) and are **documented**, not verified. No version numbers are recorded: sandbox has no crates.io access, so versions, license text and dependency graphs are **blocked/deferred**.

| Crate | Role | License | Version | Status |
|---|---|---|---|---|
| faer | dense linear algebra | needs online check | needs online check | needs_online_audit |
| statrs | descriptive stats, distributions | needs online check | needs online check | needs_online_audit |
| ndarray | array container | documented (MIT/Apache-2.0 per crates.io, unverified here) | needs online check | needs_online_audit |
| nalgebra | linear algebra | needs online check | needs online check | needs_online_audit |
| argmin | optimization | needs online check | needs online check | needs_online_audit |
| sprs | sparse LA | needs online check | needs online check | needs_online_audit |
| inferust | inference | needs online check | needs online check | needs_online_audit |
| Anofox (anofox-regression, anofox-statistics-rs) | regression/statistics | needs online check | needs online check | needs_online_audit |
| rs-stats | statistics | needs online check | needs online check | needs_online_audit |
| RustFFT, realfft | FFT | needs online check | needs online check | needs_online_audit |
| survival / prom | survival analysis | needs online check | needs online check | needs_online_audit |

Required per-crate check before adoption (offline next steps): fetch crates.io metadata + repository, record exact tag/commit, license file text, dependency tree, API maturity, MSRV, test suite; record in R03 provenance registry.

## Source files and dependency graph

Not inspectable in this sandbox (no cargo, no sources). `documented` only: faer is a BLAS replacement for dense numerics (no public statistical API); statrs is a general statistics crate; ndarray/nalgebra are linear-algebra containers/implementations; argmin is an optimization driver; Anofox/inferust/rs-stats target regression/inference with uninspected scopes. Exact dependency graphs and crate boundaries are **not verified**.

## Commands and environments

- Python 3.14.8 (`/usr/bin/python3`), unittest.
- Commands run:
  - `python3 -m unittest discover -s research/results/R02 -p "test_*.py" -v` → **11 tests, OK** (see Below)

## Results (raw artifacts)

Offline stdlib baseline (this directory), all `prototype_tested`:

- `ols_qr_reference.py`: Householder QR OLS with explicit explicit Q/R, residual variance s2 = RSS/(n-p), SE via inverse R. Tested: 30-point simulated regression (seed 42) matches closed-form 2-param OLS to 8 decimals; residuals orthogonal to design to 1e-6; dof and s2 consistency; rank-deficient input raises.
- `distributions.py`: normal pdf/cdf via erf (identity Φ(x) = 0.5*(1+erf(x/√2))); regularized incomplete gamma via series/continued-fraction (Numerical Recipes style); chi-square CDF via P(df/2, x/2); sample mean/variance with ddof.
- `test_baseline.py`: 11 unittests, all pass. Includes known values (Φ(0)=0.5, Φ(1.96)≈0.975), documented identities (P(1/2,x)=erf(√x), P(1,x)=1−e^−x, chi2(2)=1−e^−x/2), numeric integration consistency of pdf/cdf, and exact-fit/rank-deficiency OLS cases.

Raw output: `Ran 11 tests in 0.004s / OK`.

## Alternatives and tradeoffs

- Rust-first with faer/statrs: expected fastest native path, but licenses, API stability and numerical correctness are unverified here; gate must require per-method verification before adoption.
- Mature Python provider (SciPy/statsmodels): correctness-proven but adds bundled runtime/licensing/packaging burden; per STATISTICAL_ENGINE.md, permitted only where Rust is less correct or coverage insufficient.
- Own stdlib-like Rust implementation: full control, high maintenance cost; rejected as default for P0 (descriptive/OLS) but fine for validation references.
- Hybrid: Rust for P0 with Python/R independent reference (prototype here). Recommended for G1; decision owned by R11.

## Failures and uncertainty

- Rust crates: no inspection possible offline. All crate-specific claims blocked.
- No benchmarks: no Rust toolchain, no timing; not measured.
- Known limit: OLS reference uses no pivoting; rank-deficient input raises rather than returning a least-squares solution.
- Distributions: normal and chi-square identities are documented; no tail-probability cases at |x|>10 were tested; incomplete-gamma series/CF threshold (x < a+1) follows Numerical Recipes but has not been cross-checked against a published oracle.

## Risk / maintenance

- Crate abandonment/unverified license: pin exact revisions in R03; require per-method verification.
- Maintenance burden: prefer thin adapter over wide copied code.

## Recommended decision and proposed ADR

Proposed ADR (G2): P0 descriptive + OLS via faer/statrs **after** online audit, with the offline Python stdlib baseline as the independent reference (V3-style); keep an isolated stdlib/prototype reference in the repo. Do not adopt any crate solely on this matrix. Do **not** mark statrs/Anofox/inferust as validated. Until R03/R11 approval, the Rust-vs-provider decision remains **not_decided**.

## Follow-up tasks

- R03/R11: online inspection of faer, statrs, Anofox, inferust, rs-stats; license + dependency tree + MSRV + test quality; pin revisions.
- R07: build statistical validation harness using this stdlib baseline as the independent reference; predeclared tolerances.
- Add more distribution functions (t, F, beta, gamma, binomial) to the baseline as R03 evidence arrives.
