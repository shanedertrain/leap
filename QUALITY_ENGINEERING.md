# Quality and manufacturing engineering

## Scope

SPC: I-MR, X-bar/R, X-bar/S, p/np/c/u, variable sample sizes where supported, EWMA/CUSUM, multivariate extensions, Pareto, rule violations (Nelson/Western Electric selectable with precise definitions). Separate Phase I estimation/baseline from Phase II monitoring; frozen limits must not silently move as new observations arrive. Specification limits are engineering requirements, not control limits. Preserve subgroup IDs, observation order, sampling dates, exposure/denominators, baseline period, excluded records and limit estimator.

Capability: Cp/Cpk, Pp/Ppk, one-sided specifications, confidence intervals, normal and appropriate non-normal methods, target-based metrics, ppm/yield estimates. Document within-subgroup versus overall sigma estimators, stable-process assumptions, zero variance/one-sided handling and distribution fit; do not claim capability for unstable processes without warning. Avoid confusing observed defect rate with modeled tails.

Measurement systems: crossed/nested Gage R&R (ANOVA and justified alternative), repeatability/reproducibility, operator interaction, variance components, percent contribution/study variation/tolerance, number of distinct categories, bias/linearity/stability, attribute agreement and kappa. Require valid part/operator/replicate roles, balanced/unbalanced handling and explicitly report unsupported designs. Treat negative variance component handling as a documented convention, not hidden truncation.

Additional: acceptance sampling and OC curves, defect Pareto, process comparisons, uncertainty propagation, root-cause visualization and audit-ready exports. Avoid causal conclusions based only on correlation.

## Validation

Use NIST Engineering Statistics Handbook, published examples and independently implemented R/Python computations; audit formulas and conventions rather than matching screen output. Simulate in-control and shifted processes to test run-rule behavior, validate varying subgroup sizes and count denominators, and compare capability/GRR on known examples. Test missing observations, no variation, invalid subgroup sizes and one-sided limits. G5 acceptance: complete Phase I/II SPC, capability with diagnostics, crossed GRR and export. Document precise supported variants before release.
