# R07 — Statistical validation: report

## Question and scope
Define a reproducible, offline validation harness for OLS & summary-stats methods, a preregistered tolerance policy covering edge cases (collinearity, NaN/Inf, constant columns, extreme scales), and embeddable reference fixtures (NIST StRD-style). Scope: `research/results/R07/` only. No production code changes.

## Deliverables
- `validate_harness.py` — pure-stdlib offline harness: summary stats, OLS (normal equations with stable centering + partial pivoting; prototype-grade, NOT production), tolerance checker, embedded analytic fixtures.
- `test_validate_harness.py` — 16 unittest cases (documented `prototype_tested`).
- `tolerance_policy.json` — preregistered absolute+relative tolerance policy and edge-case behaviors.

## Candidate versions / links / licenses
No external dependencies added. Python 3.14 (system). Harness is original stdlib code (no copied upstream source); NIST StRD data/certified values are NOT included — see blocked items. Claim label: `documented` (constraints from VALIDATION_STRATEGY.md / STATISTICAL_ENGINE.md; scope from research/WORKSTREAMS.md R07).

## Source files / dependency graph
- `validate_harness.py` imports only `math`, `dataclasses`, `typing`, `__future__`.
- `test_validate_harness.py` imports `unittest`, `math`, and the harness. No third-party imports; no network.

## Commands and environments
- `cd research/results/R07 && python3 -m unittest -v` — 16 tests, all pass (prototype_tested).
- `cd research/results/R07 && python3 validate_harness.py` — self-check prints 4/4 PASS.
- Environment: Linux sandbox, Python 3.14.8, no network, no numpy/scipy installed (deliberate; harness is stdlib-only so it runs anywhere offline).

## Results with raw artifacts
Raw artifacts: `validate_harness.py` (harness + fixtures), `test_validate_harness.py`, `tolerance_policy.json`. Fixture pass/fail lines as printed by the harness (see Verification below).

Fixtures (all `analytic_documented` / hand-derived closed forms, NOT NIST StRD certified):
- exact_line_3pt: x=[1,2,3], y=[2,4,6] → slope 2, intercept 0, R²=1.
- exact_line_4pt_offset: x=[1,2,3,4], y=[5,7,9,11] → slope 2, intercept 3, R²=1.
- extreme_scale_offset: x=1e12+[1,2,3], y=[2,4,6] → slope 2, intercept -2e12, R²=1. This only passes with stable centering; uncentered normal equations lose all precision at 1e12 scale (verified: naive implementation returned slope ~8.2e-9 — documented failure, fixed by demeaning).
- summary_stats_1_to_5: mean 3, var_pop 2, var_sample 2.5, median 3, min 1, max 5.

## Alternatives and tradeoffs
- Normal equations + partial pivoting vs QR/SVD: normal equations are simpler and mirror the documented "normal equations where conditioning is checked" trade-off in STATISTICAL_ENGINE.md; explicitly prototype-only. QR/SVD deferred to the production method owner (R02/R07 coordination).
- Stdlib-only vs numpy/scipy: offline sandbox has neither; stdlib-only keeps CI dependency-free. Trade-off: no production performance parity.
- Analytic fixtures vs NIST StRD certified fixtures: no network access, no certified values invented. Marking this deferred rather than fabricating certified numbers.

## Failures and uncertainty
- Naive uncentered normal equations FAILED the extreme-scale fixture (slope 8.2e-9 vs expected 2.0); fixed by demeaning x and y before the solve. The 1e-6 atol for the intercept remains; R² for the offset fixture is exact.
- Sample variance/std for n<2 is NaN by construction; the policy treats singleton as `partial_not_estimable`.
- Known limit: harness is a prototype. It does NOT provide SEs, p-values, covariances, or uncertainty intervals (not claimed). It is not a certified NIST StRD oracle.

## Recommended decision
Adopt `validate_harness.py` + `tolerance_policy.json` as the preregistered prototype validation baseline. Recommended ADR (proposed, not adopted): "R07 Prototype Validation Harness" — preregister tolerances before results are observed; prohibit tolerance-widening without recorded scientific justification; require production estimator (QR/SVD) before release certification. Claim label: `prototype_tested` (harness runs and tests pass); `documented` (policy derived from strategy docs). No item is `independently_verified` — no independent oracle was used.

## Blocked / deferred (requires online fetch — DO NOT invent)
- NIST StRD certified fixtures (Norris/Longley-style): requires network access to nist.gov and specific dataset downloads/checksums. Next steps: (1) fetch NIST StRD dataset + intended conventions from the primary source, (2) record provenance and checksums in this directory, (3) re-run harness against certified values, (4) update report. Status: blocked (no network).
- Cross-platform/provider reproducibility (V7): blocked — requires CI across architectures.
- Independent R/Python oracle comparison (V3): blocked — no independent tooling/network in sandbox.

## Follow-up tasks with allowed paths and acceptance
- R02/R07 coordination: QR/SVD production estimator + SEs/covariance; allowed path `research/results/R07/` initially, then ADR for engine integration; acceptance: V1/V3 evidence and preregistered tolerances.
- NIST StRD certified fixture ingestion: allowed path `research/results/R07/`; acceptance: fixtures carry documented provenance/checksums and `independently_verified` labels.
- V5/V6 property-based and simulation tests: deferred, needs property-test framework or pinned-seed simulation harness.

## Risk / maintenance
Linear/OLS correctness is the critical risk; harness guards rank deficiency, empty, NaN/Inf and extreme scales. Maintain by rerunning unittest suite on every change to the harness. Prototype code is not to be presented as a release validation baseline.

## Follow-up register / labels summary
- Documented (strategy docs, fixture analytic closed forms): report policy and fixture design.
- Prototype_tested (this sandbox): harness runs; 16/16 unittests pass; 4/4 fixtures pass.
- Blocked: NIST StRD certified values, independent oracles, cross-platform runs.
