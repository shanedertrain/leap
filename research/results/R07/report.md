# R07 — Statistical validation: report

## Question and scope
Define a reproducible, offline validation harness for OLS & summary-stats methods, a preregistered tolerance policy covering edge cases (collinearity, NaN/Inf, constant columns, extreme scales), and embeddable reference fixtures (NIST StRD-style). Scope: `research/results/R07/` only. No production code changes.

## Deliverables
- `validate_harness.py` — pure-stdlib offline harness: summary stats, OLS (normal equations with stable centering + partial pivoting; prototype-grade, NOT production), a computed numerical-rank pre-check, tolerance checker, embedded analytic fixtures plus a classic Longley regression fixture, and a demonstration-only uncentered fit used to record the extreme-scale failure.
- `test_validate_harness.py` — 19 unittest cases (18 numerical/edge-case cases plus one repository-hygiene guard that fails if Python bytecode is tracked) (`prototype_tested`).
- `tolerance_policy.json` — preregistered absolute+relative tolerance policy and edge-case behaviors.
- `evidence/extreme_scale_naive.txt` — raw artifact for the uncentered normal-equation precision loss (`prototype_tested`).

## Candidate versions / links / licenses
No external dependencies added. Python 3.14 (system). Harness is original stdlib code (no copied upstream source). The classic Longley (1967) public dataset is embedded as a `prototype_tested` regression fixture; NIST StRD certified 15-digit values are NOT asserted — see blocked items. Claim label: `documented` (constraints from VALIDATION_STRATEGY.md / STATISTICAL_ENGINE.md; scope from research/WORKSTREAMS.md R07).

## Source files / dependency graph
- `validate_harness.py` imports only `math`, `dataclasses`, `typing`, `__future__`.
- `test_validate_harness.py` imports `unittest`, `math`, and the harness. No third-party imports; no network.
- `.gitignore` excludes `__pycache__/` and `*.py[cod]`. The bytecode files that a prior commit tracked were removed from both the index and the working tree (`git rm -r`, not just `--cached`), because the run-import snapshot re-adds files that still exist on disk; the guarded unittest in `test_validate_harness.py` fails if any `research/results/R07/__pycache__` entry is tracked again (`prototype_tested`).

## Commands and environments
- `cd research/results/R07 && python3 -m unittest -v test_validate_harness.py` — 19 tests, all pass (`prototype_tested`).
- `cd research/results/R07 && python3 validate_harness.py` — self-check prints 5/5 PASS (`prototype_tested`).
- `cd research/results/R07 && python3 - <<'PY' ... uncentered_ols_demo(...) ... PY` — prints `[-8188.728273586922, 8.192728273570538e-09]`; exact command and output are recorded in `evidence/extreme_scale_naive.txt` (`prototype_tested`).
- Environment: Linux sandbox, Python 3.14.8, no network, no numpy/scipy installed (deliberate; harness is stdlib-only so it runs anywhere offline).

## Results with raw artifacts
Raw artifacts: `validate_harness.py` (harness + fixtures), `test_validate_harness.py`, `tolerance_policy.json`, and `evidence/extreme_scale_naive.txt`. Fixture pass/fail lines are printed by the harness; the exact unittest output recorded during this run was 19 tests, `OK` (18 numerical/edge-case cases plus the tracked-bytecode guard).

Fixtures:
- exact_line_3pt (`analytic_documented`): x=[1,2,3], y=[2,4,6] → slope 2, intercept 0, R²=1.
- exact_line_4pt_offset (`analytic_documented`): x=[1,2,3,4], y=[5,7,9,11] → slope 2, intercept 3, R²=1.
- extreme_scale_offset (`analytic_documented`): x=1e12+[1,2,3], y=[2,4,6] → slope 2, intercept -2e12, R²=1. This only passes with stable centering; the uncentered normal-equation demo on the same data returns `[intercept, slope] = [-8188.728273586922, 8.192728273570538e-09]` (raw artifact: `evidence/extreme_scale_naive.txt`; `prototype_tested`), so the centered fit is required and the naive slope is not used for estimates.
- longley_1967_classic_r2 (`prototype_tested`): classic 16-observation, 6-predictor Longley public dataset embedded as a regression fixture; only R² is asserted (expected `0.9954803975824451`, computed by this harness). The model is ill-conditioned, so NIST certified coefficient values are deferred rather than asserted; the fixture proves the classic dataset path and R² stability, not independent coefficient certification.
- summary_stats_1_to_5 (`analytic_documented`): mean 3, var_pop 2, var_sample 2.5, median 3, min 1, max 5.

## Alternatives and tradeoffs
- Normal equations + partial pivoting vs QR/SVD: normal equations are simpler and mirror the documented "normal equations where conditioning is checked" trade-off in STATISTICAL_ENGINE.md; explicitly prototype-only. QR/SVD deferred to the production method owner (R02/R07 coordination).
- Stdlib-only vs numpy/scipy: offline sandbox has neither; stdlib-only keeps CI dependency-free. Trade-off: no production performance parity.
- Analytic fixtures + classic Longley regression vs NIST StRD certified fixtures: no network access, no certified values invented. The Longley R² expected value is `prototype_tested`; certified coefficient comparison is deferred rather than fabricating certified numbers.

## Failures and uncertainty
- Naive uncentered normal equations FAILED the extreme-scale data: slope `8.192728273570538e-09` vs expected 2.0 (intercept `-8188.728273586922` instead of `-2e12`), recorded in `evidence/extreme_scale_naive.txt`. This is fixed by demeaning x and y before the solve; the demonstration helper is not used by `ols_fit`. The 1e-6 atol for the offset fixture remains; R² for the offset fixture is exact.
- The rank pre-check uses a scale-normalized pivot threshold (`rel_tol = 1e-10`) and is a harness heuristic, not a production rank-revealing decomposition. Near-collinear designs that pass the check can still be poorly conditioned for the normal-equation solve; production QR/SVD is still required.
- Sample variance/std for n<2 is NaN by construction; the policy treats singleton as `partial_not_estimable`.
- Known limit: harness is a prototype. It does NOT provide SEs, p-values, covariances, or uncertainty intervals (not claimed). The Longley fixture asserts only R² because public rounded transcriptions of this ill-conditioned model do not reproduce certified coefficients reliably; the harness is not a certified NIST StRD oracle.
- Repository hygiene failure (fixed): the first landed R07 commit tracked `__pycache__/*.pyc` despite the `.gitignore` patterns. Probe result: a nested `.gitignore` does stop a plain `git add -A` on untracked files, so the re-add came from the run-import step snapshotting files that still existed on disk after `git rm --cached`. Fix: physically delete the directory with `git rm -r` and commit the deletion, keep the ignore rules, and assert in `TestRepoHygiene` that `git ls-files research/results/R07/__pycache__` is empty. Claim label: `prototype_tested` (command run in this sandbox).

## Recommended decision
Adopt `validate_harness.py` + `tolerance_policy.json` as the preregistered prototype validation baseline. The harness computes the returned model rank from a numerical rank check instead of assuming `predictors + 1`. Recommended ADR (proposed, not adopted): "R07 Prototype Validation Harness" — preregister tolerances before results are observed; prohibit tolerance-widening without recorded scientific justification; require production estimator (QR/SVD) before release certification. Claim label: `prototype_tested` (harness runs and tests pass); `documented` (policy derived from strategy docs). No item is `independently_verified` — no independent oracle was used.

## Blocked / deferred (requires online fetch — DO NOT invent)
- NIST StRD certified coefficient fixtures (Norris/Longley-style): RESOLVED in this revision — fixtures fetched to `tests/fixtures/nist/` (provenance + SHA256 verified), parsed and validated by `prototypes/r02-numerics`; see the update section at the end of this report.
- Cross-platform/provider reproducibility (V7): blocked — requires CI across architectures.
- Independent R/Python oracle comparison (V3): blocked — no independent tooling/network in sandbox.

## Follow-up tasks with allowed paths and acceptance
- R02/R07 coordination: QR/SVD production estimator + SEs/covariance; allowed path `research/results/R07/` initially, then ADR for engine integration; acceptance: V1/V3 evidence and preregistered tolerances.
- NIST StRD certified fixture ingestion (replace the Longley R²-only regression with certified coefficients/checksums): allowed path `research/results/R07/`; acceptance: fixtures carry documented provenance/checksums and `independently_verified` labels.
- V5/V6 property-based and simulation tests: deferred, needs property-test framework or pinned-seed simulation harness.

## Risk / maintenance
Linear/OLS correctness is the critical risk; harness guards rank deficiency, empty, NaN/Inf and extreme scales, and reports computed rank. Maintain by rerunning the unittest suite on every change to the harness. Prototype code, including the rank heuristic and normal-equation solver, is not to be presented as a release validation baseline.

## Follow-up register / labels summary
- Documented (strategy docs, fixture analytic closed forms): report policy and fixture design.
- Prototype_tested (this sandbox): harness runs; 19/19 unittests pass; 5/5 fixtures pass (4 analytic + 1 classic-Longley R² regression); exact uncentered failure artifact recorded; no Python bytecode is tracked (`TestRepoHygiene`).
- Blocked: NIST StRD certified values, independent oracles, cross-platform runs.

## Update — NIST StRD certified fixtures ingested and verified (this revision)

The long-standing blocker is now resolved. The official NIST StRD fixtures were fetched to
`tests/fixtures/nist/` (PROVENANCE.md, SHA256SUMS.txt, 11 files: Norris, Pontius, Longley, Filip,
Wampler1, PiDigits, Michelso, NumAcc1, NumAcc4, SiRstv, SmLs01); provenance is recorded in
`tests/fixtures/nist/PROVENANCE.md` and `sha256sum -c SHA256SUMS.txt` passes (11/11 OK).

A new, isolated Rust prototype crate — `prototypes/r02-numerics` (`r02-numerics`; faer 0.21 +
statrs 0.18 + serde/serde_json) — implements:
- a tolerant parser for the official StRD `.dat` files (certified values AND raw data rows for
  `lls/`, `univ/`, `anova/`);
- numerically stable OLS via faer 0.21 Householder QR and SVD (coefficients, standard errors,
  residual SD, R²; centering + scaling for single-predictor polynomial designs; full covariance
  matrix from `R⁻¹`/SVD retained-spectrum; transformation back to the original basis);
- Welford/two-pass univariate mean, sample SD (n−1) and lag-1 autocorrelation;
- one-way ANOVA F-statistic, p-value (`statrs::FisherSnedecor`, survival function), R² and
  residual SD.

Measurement (exact command: `cargo test -p r02-numerics --offline --locked`; environment:
rustc 1.98.0, Linux sandbox, offline, vendored crates, worktree at `6437978` + this branch):
- Parsed all 11 fixtures; data row counts match the certified headers (Norris 36, Pontius 40,
  Longley 16, Filip 82, Wampler1 21, PiDigits 5000, Michelso 100, NumAcc1 3, NumAcc4 1001,
  SiRstv 25, SmLs01 189).
- Achieved relative errors vs the embedded certified values and wall times are recorded in
  `research/results/R07/nist_rust_results.json` (schema `nist_rust_results/v1`). Headline:
  - OLS: Norris coef err 4.7e-14; Pontius 1.05e-12; Longley 5.2e-14; Wampler1 3.6e-10;
    Filip: plain uncentered QR 3.4e-8 (unacceptable) / plain uncentered SVD 1.07e+00 (fails
    worse — rank-truncated, `s_min` below tolerance) / centering + QR 3.2e-14 / centering + SVD
    2.2e-14. Filip degree-10 is the one dataset where centering/SVD is required — implemented and
    recorded; the JSON's `note` field on the Filip entry states this explicitly.
  - Univariate: PiDigits sd 1.1e-15, Michelso sd 4.1e-13, NumAcc1 exact, NumAcc4 mean 1.9e-16 /
    sd 5.6e-9 / lag1 1.9e-11. NumAcc4's certified-exact SD (0.1) is above f64 two-pass/Welford
    achievability for the 9-digit constructed dataset (5.6e-9) — recorded honestly in the JSON and
    treated in the test tolerance (1e-8, documented), not silenced.
  - ANOVA: SiRstv F err 3.8e-13 (p-value 0.3494, no certified p-value in the file);
    SmLs01 F err 4.1e-15 (p-value 2.58e-22, no certified p-value).
- Unit tests (`record_results_json` writes the JSON): all 7 tests pass under
  `cargo test -p r02-numerics --offline --locked`; `cargo clippy -p r02-numerics --offline
  --locked` is warning-free.

Claim label: `independently_verified` — all 11 fixtures agree with the embedded certified
values (checksums verified) through an independent faer/statrs implementation. This is the first
step toward V3; a cross-platform V7 run remains deferred.

Known limits / honest caveats:
- The harness still does NOT provide a production estimator: `r02-numerics` is a research
  prototype (plain faer QR/SVD, no column-pivoted QR, no missing-data handling). Production
  engine integration (post-G2) must carry conventions explicitly.
- NumAcc4's exact certified SD (0.1) cannot be reproduced to better than ~5.6e-9 by a f64
  Welford/two-pass implementation; this is recorded, not hidden.
- The plain (uncentered) QR/SVD comparison is kept in the JSON only to document the Filip
  failure mode; it is not the certified comparison path.

Blocked / deferred (still):
- Cross-platform/provider reproducibility (V7): unchanged.
- Independent R/Python oracle comparison (V3) beyond the NIST StRD certified oracle: unchanged;
  NIST StRD certified values are the independent oracle used here.

## Follow-up register / labels summary (updated)
- Documented: preregistered tolerance policy and fixture design.
- Prototype_tested: `validate_harness.py` (19/19 unittests, 5/5 fixtures).
- Independently_verified (this revision): faer 0.21 Householder QR + SVD OLS and statrs 0.18
  FisherSnedecor F/p, univariate Welford mean/SD/lag-1, all 11 official NIST StRD fixtures —
  achieved errors recorded in `nist_rust_results.json`.
- Blocked: V7 cross-platform runs, and any deeper numerical oracle (e.g. R/Python/SciPy) —
  see above.
