# Statistical analysis engine

## Contract

An analysis is a versioned deterministic request where feasible, not a widget callback. The registry records stable analysis ID, semantic method version, supported data roles, required modeling types, options/defaults, references, diagnostic requirements, provider capabilities and validation status. Use a typed Rust trait internally, a versioned serializable schema externally. Do not bake Python/R object types into public results.

Request: dataset/version, selected column IDs and roles, scope/mask, missingness and weight convention, parameters, confidence level, random seed (when applicable), resource policy. Validate at UI and engine boundaries. Role checking must distinguish observation weights, frequency weights, exposure, offsets, subjects, blocks, strata and censoring indicators.

Result: status (success/warnings/not estimable/nonconverged/cancelled/failed), structured tables with typed values/units/labels, statistics and degrees of freedom, uncertainty intervals, diagnostic tests, warnings with code and context, plot specs, included/excluded counts and row mappings, optional model artifact and prediction capabilities. Record algorithm implementation, provider and versions, numerical options, seed, data identity, request hash and time. Preserve precision in export; formatting separate. Do not emit NaN as an ambiguous JSON number; encode missing/not estimable with explicit reasons. Distinguish partial diagnostic output from valid completed results.

## Providers

Rust-first where verified: Arrow kernels, faer, statrs, RustFFT, and vetted inference libraries. Mature Python/R/native providers are permitted when necessary for correctness and coverage. Select method by method; keep independent validation implementation even when porting. Local provider process uses framed versioned control messages plus bounded Arrow IPC files/streams, explicit timeouts/cancellation, controlled environment, crash recovery and version handshake. Never load untrusted serialized Python objects. Bundled packages must be pinned, redistributable and tested on every OS; use no runtime package downloads. If an advanced method is not bundled, do not advertise it as a shipped offline feature.

## Modeling conventions and diagnostics

Specify intercept, contrasts/reference level, sums-of-squares type, estimator, degrees of freedom, tail definitions, correction method, variance estimator, optimizer/tolerances, regularization, transformation and missingness. Use stable numerical methods (QR/SVD rather than normal equations where ill-conditioned; compensated/mergeable sums where appropriate; survival/log-tail functions for tiny p-values). Report rank, conditioning, convergence, separation, influence, residual assumptions and extrapolation; don't silently drop predictors. Separate exploratory inference from confirmatory use. Never equate a p-value with probability of the null hypothesis or association with causality.

## Common prediction interface

Model artifact includes feature schema, preprocessing, encodings, training ranges/support, coefficients/parameters, covariance or uncertainty capability, provider version and model type. `predict()` accepts validated factor assignments or table and returns responses with supported uncertainty (mean CI vs observation PI distinguished). Advertise gradients, constraints, simulation or uncertainty only if actually supported. Shared profiler varies one factor with others fixed, exposes interactions and warns about extrapolation or infeasible combinations. Multi-response desirability uses explicit transformations, weights and direction; optimizer reports seed, feasibility, bounds, convergence, objective and local/global limitations. No unsupported uncertainty estimate.

## Workflow and result lifecycle

Analyze an immutable snapshot; cancellation produces no silently committed partial result. If data/metadata changes, retain result with stale indication and explicit rerun; live recomputation is opt-in, debounced and cancellable. Persist analysis specs and results; reopening must not rerun untrusted code. CLI and GUI call same registry. Versioned workflow DAG defines dependencies and artifact lineage, cycle detection, invalidation, deterministic replay, parameters, seeds and independent export.

## First modules

P0: descriptive, distribution, correlations, OLS, t tests, basic ANOVA and diagnostic plots. G3 specifically needs descriptive and OLS only. P1: DOE, profiler, SPC, capability, measurement systems and reliability. See registry and roadmap. Each module must pass VALIDATION_STRATEGY.md and independent review before being presented as validated.
