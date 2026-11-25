# Statistical validation and quality gates

Statistical correctness is a release gate independent of software correctness. The method owner documents the exact estimand, assumptions, algorithm, options/defaults, units, missingness, weights, uncertainty, numerical conventions and limitations before implementation. A different reviewer approves the validation plan and numerical tolerances before observing candidate results. Never widen tolerances to make a failed implementation pass without recorded scientific justification and re-review.

## Required evidence levels

| Level | Evidence | Applicability |
|---|---|---|
| V1 | Analytic examples and exact invariants | Every numerical method |
| V2 | Published/reference datasets (NIST where relevant) | Every applicable method |
| V3 | Differential tests against independently implemented R/Python or published algorithm | Every inference/modeling method |
| V4 | Property-based tests and metamorphic relations | All applicable operations |
| V5 | Extreme, degenerate, ill-conditioned and missing inputs | Every method |
| V6 | Simulation of coverage, type I error, power, optimizer or design properties | Where statistically meaningful |
| V7 | Platform/provider reproducibility and precision budget | Shipped methods |
| V8 | Independent methodological review | All released statistical methods |

NIST StRD: https://www.nist.gov/itl/sed/products-services/statistical-reference-data-sets-strd ; NIST Engineering Statistics Handbook: https://www.itl.nist.gov/div898/handbook/ . Inspect specific datasets and their intended conventions; retain provenance and checksums. Reference R/Python versions, scripts, seeds, inputs, expected outputs and tolerances are versioned. Reference tools must not share the candidate implementation or flawed common fixture generator; where independent computation is unavailable, require an analytical/published reference and explicit limitation. JMP comparison is optional corroboration, not ground truth. Do not depend on proprietary JMP installs in public CI.

## Numerical test design

Use absolute + relative error bounds (`abs(actual-expected) <= atol + rtol*abs(expected)`), scale-aware tolerances, exact comparisons for counts/IDs and separately justified bounds for tail probabilities and near-zero values. Use log-probabilities/relative errors in extreme tails where appropriate; check NaN, infinities and undefined outputs explicitly. For randomized tests use pinned RNG/seed, replicate count, statistical acceptance interval and expected false-failure rate; do not require exact simulated estimates. Compare full result contracts (coefficients, SE, covariance, degrees of freedom, CI/PI, residuals, warnings, included IDs), not just p-values. Distinguish algorithmic approximation from floating-point tolerance. Test reproducibility across CPU architectures, thread counts, BLAS implementations and providers; bitwise equality only where promised.

Edge matrix: empty/all-null, singleton, constants, all-censored, zero variance, sparse categories, duplicate/collinear columns, rank deficiency, separation, nonconvergence, extreme tails, cancellation, huge offset/tiny variation, mixed missing values, unbalanced designs, invalid weights, nonpositive log values, large sample sizes and overflow. Test scale/shift/permutation invariants only when mathematically valid. Ensure failed and non-estimable outputs never look like successful numerical results.

## Independent gate procedure

1. Verify method definition and reference provenance; establish predeclared tolerances and fixtures.
2. Worker implements fail-first regression tests, unit tests and integration paths; record before/after evidence.
3. Separate reviewer runs reference scripts, candidate and property tests; inspect code, assumptions and convention mismatches. Avoid treating two agents using the same code/model as independent numerical oracles.
4. Check UI/CLI result equivalence, selection scope, reproducibility metadata, error states, performance/cancellation and license.
5. Record approval, unresolved limitations and validation level in registry. Experimental feature must be clearly labeled or excluded from release; critical incorrect results block release.

Release CI includes fast deterministic tests on each change; slow statistical simulations, cross-platform checks, packaging and benchmark regression in scheduled/release jobs. Store raw evidence and machine-readable reports; do not suppress tests without reviewed expiry and replacement. Human statistical expert review is strongly preferred for advanced DOE, inference and reliability; if unavailable, restrict claims and release status accordingly.
