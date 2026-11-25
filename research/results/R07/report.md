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
- NIST StRD certified coefficient fixtures (Norris/Longley-style): the classic Longley data is embedded, but the certified coefficient values/checksums require network access to nist.gov. Next steps: (1) fetch NIST StRD dataset + intended conventions from the primary source, (2) record provenance and checksums in this directory, (3) re-run harness against certified values, (4) update report. Status: blocked (no network).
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
